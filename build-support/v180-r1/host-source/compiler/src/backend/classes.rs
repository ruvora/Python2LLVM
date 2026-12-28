use std::collections::{BTreeMap, BTreeSet};

use rustc_span::{Ident, Span, Symbol};
use rustpython_parser::ast::Ranged;

use super::{Lowering, Type, b, p, r};
use crate::classes::{ClassInfo, MethodInfo, MethodKind};

enum ClassSlot {
    Token(String),
    Field(String, String, Type),
    Default(String, String, String, Type),
}

#[derive(Clone)]
struct ClassArgument {
    dynamic: bool,
    keyword: Option<String>,
    name: String,
    ty: Type,
}

impl Lowering<'_> {
    pub(super) fn class_protocol_call(
        &self,
        receiver: Box<r::Expr>,
        class: &str,
        method: &str,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let base = self.program.classes[class]
            .methods
            .get(method)
            .ok_or_else(|| {
                format!(
                    "class {} has no method {method}",
                    self.class_display_name(class)
                )
            })?;
        let expected = self.method_result_type(base);
        self.map_class_cases(
            receiver,
            &self.class_cases(class),
            span,
            &mut |actual, receiver| {
                let selected = &self.program.classes[actual].methods[method];
                self.invoke_class_method(selected, actual, receiver, &[], &expected, span)
            },
        )
    }
    fn class_display_name(&self, name: &str) -> String {
        let mut display = self
            .program
            .generic_instances
            .get(name)
            .cloned()
            .unwrap_or_else(|| name.to_owned());
        if let Some(mapping) = &self.program.source_map {
            let mut symbols = mapping
                .files()
                .iter()
                .flat_map(|file| file.symbols.iter())
                .collect::<Vec<_>>();
            symbols.sort_by_key(|(_, generated)| std::cmp::Reverse(generated.len()));
            for (original, generated) in symbols {
                display = display.replace(generated, original);
            }
        }
        display
    }
    fn class_slots(&self) -> Vec<ClassSlot> {
        let mut slots = Vec::new();
        for (name, class) in &self.program.classes {
            slots.push(ClassSlot::Token(name.clone()));
            for (field, ty) in &class.fields {
                slots.push(ClassSlot::Field(name.clone(), field.clone(), ty.clone()));
            }
            for method in own_class_methods(class) {
                for parameter in method.defaults.keys() {
                    if let Some((_, ty)) = method
                        .signature
                        .parameters
                        .iter()
                        .find(|(name, _)| name == parameter)
                    {
                        slots.push(ClassSlot::Default(
                            name.clone(),
                            method.name.clone(),
                            parameter.clone(),
                            ty.clone(),
                        ));
                    }
                }
            }
        }
        slots
    }

    pub(super) fn class_slot_count(&self) -> usize {
        self.class_slots().len()
    }

    pub(super) fn class_worker_slots(&self, class: &str) -> Vec<(usize, Type, String)> {
        let relevant = self
            .class_cases(class)
            .iter()
            .flat_map(|actual| self.program.classes[actual].mro.iter().cloned())
            .collect::<BTreeSet<_>>();
        self.class_slots()
            .into_iter()
            .enumerate()
            .filter_map(|(offset, slot)| {
                let (owner, ty, label) = match slot {
                    ClassSlot::Token(owner) => (
                        owner.clone(),
                        Type::ClassObject(owner.clone()),
                        self.class_display_name(&owner),
                    ),
                    ClassSlot::Field(owner, field, ty) => (
                        owner.clone(),
                        ty,
                        format!("{}.{}", self.class_display_name(&owner), field),
                    ),
                    ClassSlot::Default(owner, method, parameter, ty) => (
                        owner.clone(),
                        ty,
                        format!(
                            "{}.{} default {}",
                            self.class_display_name(&owner),
                            method,
                            parameter
                        ),
                    ),
                };
                relevant.contains(&owner).then_some((
                    self.base_context_slot_count() + offset,
                    ty,
                    label,
                ))
            })
            .collect()
    }
    pub(super) fn module_class_slots(
        &self,
        owners: &BTreeSet<String>,
    ) -> Vec<(usize, Type, String)> {
        self.class_slots()
            .into_iter()
            .enumerate()
            .filter_map(|(offset, slot)| {
                let (owner, ty, label) = match slot {
                    ClassSlot::Token(owner) => (
                        owner.clone(),
                        Type::ClassObject(owner.clone()),
                        self.class_display_name(&owner),
                    ),
                    ClassSlot::Field(owner, field, ty) => (
                        owner.clone(),
                        ty,
                        format!("{}.{}", self.class_display_name(&owner), field),
                    ),
                    ClassSlot::Default(owner, method, parameter, ty) => (
                        owner.clone(),
                        ty,
                        format!(
                            "{}.{} default {}",
                            self.class_display_name(&owner),
                            method,
                            parameter
                        ),
                    ),
                };
                owners.contains(&owner).then_some((
                    self.base_context_slot_count() + offset,
                    ty,
                    label,
                ))
            })
            .collect()
    }

    pub(super) fn class_context_types(&self, span: Span) -> Result<Vec<Box<r::Ty>>, String> {
        self.class_slots()
            .into_iter()
            .map(|slot| {
                let ty = match slot {
                    ClassSlot::Token(_) => b::ty_path("pyrustc_runtime::ClassToken", vec![], span),
                    ClassSlot::Field(_, _, ty) | ClassSlot::Default(_, _, _, ty) => {
                        self.native_type(&ty, span)?
                    }
                };
                Ok(b::ty_path("pyrustc_runtime::Global", vec![ty], span))
            })
            .collect()
    }

    fn class_slot(
        &self,
        selected: impl Fn(&ClassSlot) -> bool,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let offset = self
            .class_slots()
            .iter()
            .position(selected)
            .ok_or("class context slot is missing")?;
        Ok(self.context_slot(self.base_context_slot_count() + offset, span))
    }

    pub(super) fn class_token_slot(&self, name: &str, span: Span) -> Result<Box<r::Expr>, String> {
        self.class_slot(
            |slot| matches!(slot, ClassSlot::Token(candidate) if candidate == name),
            span,
        )
    }

    fn class_field_slot(
        &self,
        owner: &str,
        field: &str,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        self.class_slot(|slot| matches!(slot, ClassSlot::Field(class, name, _) if class == owner && name == field), span)
    }

    fn class_default_slot(
        &self,
        owner: &str,
        method: &str,
        parameter: &str,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        self.class_slot(|slot| matches!(slot, ClassSlot::Default(class, name, argument, _) if class == owner && name == method && argument == parameter), span)
    }

    fn class_cases(&self, name: &str) -> Vec<String> {
        self.program
            .classes
            .iter()
            .filter(|(_, class)| class.mro.iter().any(|ancestor| ancestor == name))
            .map(|(name, _)| name.clone())
            .collect()
    }

    fn concrete_class_type(&self, name: &str, span: Span) -> Box<r::Ty> {
        b::ty_path(
            "pyrustc_runtime::Object",
            vec![b::ty_path(&data_name(name), vec![], span)],
            span,
        )
    }

    fn class_sum_type(&self, cases: &[String], span: Span) -> Result<Box<r::Ty>, String> {
        match cases {
            [] => Err("class hierarchy has no concrete representation".to_owned()),
            [name] => Ok(self.concrete_class_type(name, span)),
            [first, rest @ ..] => Ok(b::ty_path(
                "pyrustc_runtime::Union2",
                vec![
                    self.concrete_class_type(first, span),
                    self.class_sum_type(rest, span)?,
                ],
                span,
            )),
        }
    }

    pub(super) fn class_native_type(&self, name: &str, span: Span) -> Result<Box<r::Ty>, String> {
        self.class_sum_type(&self.class_cases(name), span)
    }

    pub(super) fn class_accepts(&self, target: &Type, source: &Type) -> bool {
        match (target, source) {
            (Type::Class(base), Type::Class(derived))
            | (Type::ClassObject(base), Type::ClassObject(derived)) => self
                .program
                .classes
                .get(derived)
                .is_some_and(|class| class.mro.contains(base)),
            (Type::Union(expected), Type::Union(actual)) => actual.iter().all(|ty| {
                expected
                    .iter()
                    .any(|expected| self.class_accepts(expected, ty))
            }),
            (Type::Union(expected), actual) => expected
                .iter()
                .any(|expected| self.class_accepts(expected, actual)),
            _ => target.accepts(source),
        }
    }

    fn inject_concrete_class(
        &self,
        value: Box<r::Expr>,
        actual: &str,
        target: &str,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let cases = self.class_cases(target);
        let position = cases.iter().position(|name| name == actual);
        let Some(position) = position else {
            return Ok(b::try_expr(
                b::call(
                    "pyrustc_runtime::class_cast_error",
                    vec![b::lit_str(target, span)],
                    span,
                ),
                span,
            ));
        };
        let mut value = value;
        if position + 1 < cases.len() {
            value = b::call("pyrustc_runtime::Union2::A", vec![value], span);
        }
        for _ in 0..position {
            value = b::call("pyrustc_runtime::Union2::B", vec![value], span);
        }
        let name = "py_injected_class_value";
        Ok(b::block_expr(
            vec![b::binding(
                name,
                Some(self.class_native_type(target, span)?),
                Some(value),
                span,
            )],
            Some(b::name(name, span)),
            span,
        ))
    }

    fn map_class_cases(
        &self,
        value: Box<r::Expr>,
        cases: &[String],
        span: Span,
        branch: &mut impl FnMut(&str, Box<r::Expr>) -> Result<Box<r::Expr>, String>,
    ) -> Result<Box<r::Expr>, String> {
        match cases {
            [] => Err("class dispatch has no possible concrete type".to_owned()),
            [name] => branch(
                name,
                b::try_expr(b::method(value, "checked", vec![], span), span),
            ),
            [first, rest @ ..] => {
                let name = "py_class_variant";
                let positive = branch(
                    first,
                    b::try_expr(
                        b::method(
                            b::try_expr(b::method(b::name(name, span), "as_a", vec![], span), span),
                            "checked",
                            vec![],
                            span,
                        ),
                        span,
                    ),
                )?;
                let negative = self.map_class_cases(
                    b::try_expr(b::method(b::name(name, span), "as_b", vec![], span), span),
                    rest,
                    span,
                    branch,
                )?;
                let condition = b::method(b::name(name, span), "is_a", vec![], span);
                let selected = conditional(condition, positive, negative, span);
                Ok(b::block_expr(
                    vec![b::binding(name, None, Some(value), span)],
                    Some(selected),
                    span,
                ))
            }
        }
    }

    fn map_class_object_cases(
        &self,
        value: Box<r::Expr>,
        class: &str,
        span: Span,
        branch: &mut impl FnMut(&str) -> Result<Box<r::Expr>, String>,
    ) -> Result<Box<r::Expr>, String> {
        let token = "py_dynamic_class_token";
        let mut result = b::try_expr(
            b::call(
                "pyrustc_runtime::class_type_error",
                vec![b::lit_str(
                    "class object is outside its declared class hierarchy",
                    span,
                )],
                span,
            ),
            span,
        );
        for actual in self.class_cases(class).iter().rev() {
            let condition = b::try_expr(
                b::call(
                    "pyrustc_runtime::class_matches",
                    vec![
                        b::borrow(b::name(token, span), span),
                        b::borrow(self.class_token_slot(actual, span)?, span),
                    ],
                    span,
                ),
                span,
            );
            result = conditional(condition, branch(actual)?, result, span);
        }
        Ok(b::block_expr(
            vec![b::binding(token, None, Some(value), span)],
            Some(result),
            span,
        ))
    }

    pub(super) fn class_coerce(
        &self,
        value: Box<r::Expr>,
        source: &Type,
        target: &Type,
        span: Span,
    ) -> Result<Option<Box<r::Expr>>, String> {
        if let (Type::ClassObject(source), Type::ClassObject(target)) = (source, target) {
            if self.program.classes[source].mro.contains(target) {
                return Ok(Some(value));
            }
            let name = "py_class_object_cast";
            let checked = self.map_class_object_cases(
                b::method(b::name(name, span), "clone", vec![], span),
                target,
                span,
                &mut |_| Ok(b::name(name, span)),
            )?;
            return Ok(Some(b::block_expr(
                vec![b::binding(name, None, Some(value), span)],
                Some(checked),
                span,
            )));
        }
        let (Type::Class(source), Type::Class(target)) = (source, target) else {
            return Ok(None);
        };
        let result = self.map_class_cases(
            value,
            &self.class_cases(source),
            span,
            &mut |actual, value| self.inject_concrete_class(value, actual, target, span),
        )?;
        Ok(Some(result))
    }

    pub(super) fn class_variant_test(
        &self,
        value: Box<r::Expr>,
        source: &Type,
        target: &Type,
        span: Span,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let (Type::Class(source), Type::Class(target)) = (source, target) else {
            return Ok(None);
        };
        let result = self.map_class_cases(
            value,
            &self.class_cases(source),
            span,
            &mut |actual, value| {
                let matches = self.program.classes[actual].mro.contains(target);
                Ok(b::block_expr(
                    vec![b::stmt(b::call("drop", vec![value], span), span)],
                    Some(b::lit_bool(matches, span)),
                    span,
                ))
            },
        )?;
        Ok(Some(result))
    }

    pub(super) fn class_items(&mut self) -> Result<Vec<Box<r::Item>>, String> {
        let classes = self.program.classes.values().cloned().collect::<Vec<_>>();
        let mut items = Vec::new();
        for class in classes {
            let span = self.span(&class.definition);
            let fields = class
                .fields
                .iter()
                .map(|(name, ty)| {
                    Ok(r::FieldDef {
                        attrs: Default::default(),
                        id: r::DUMMY_NODE_ID,
                        span,
                        vis: r::Visibility {
                            kind: r::VisibilityKind::Inherited,
                            span,
                        },
                        extras: None,
                        ident: Some(Ident::new(Symbol::intern(&field_name(name)), span)),
                        ty: b::ty_path(
                            "pyrustc_runtime::Cell",
                            vec![self.native_type(ty, span)?],
                            span,
                        ),
                        is_placeholder: false,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;
            let data = r::VariantData::Struct {
                fields: fields.into(),
                recovered: r::Recovered::No,
            };
            items.push(b::item(
                r::ItemKind::Struct(
                    Ident::new(Symbol::intern(&data_name(&class.name)), span),
                    r::Generics {
                        span,
                        ..Default::default()
                    },
                    data,
                ),
                span,
            ));
            for method in own_class_methods(&class) {
                let mut definition = method.definition.clone();
                definition.name = format!("{}::{}", method.owner, method.name).into();
                items.push(self.lower_function_item(
                    &definition,
                    &method.signature,
                    &method_name(&method.owner, &method.name),
                )?);
            }
        }
        Ok(items)
    }

    pub(super) fn class_statement(
        &mut self,
        definition: &p::StmtClassDef,
    ) -> Result<Vec<r::Stmt>, String> {
        let span = self.span(definition);
        let class = self
            .program
            .classes
            .get(definition.name.as_str())
            .cloned()
            .ok_or("class has no checked metadata")?;
        let mut body = Vec::new();
        for base in &class.bases {
            body.push(b::stmt(self.read_class_token(base, span)?, span));
        }
        let previous_variables = self.variables.clone();
        let previous_cells = self.cells.clone();
        let previous_protected = self.protected_locals.clone();
        let lowered = (|| {
            for item in &definition.body {
                match item {
                    p::Stmt::AnnAssign(field) => {
                        if let (p::Expr::Name(name), Some(value)) = (&*field.target, &field.value) {
                            let lowered = self.expression(value)?;
                            let lowered = self.coerce(
                                lowered,
                                &self.kind(value)?,
                                &class.class_variables[name.id.as_str()],
                                self.span(&**value),
                            )?;
                            let slot =
                                self.class_field_slot(&class.name, name.id.as_str(), span)?;
                            body.push(b::stmt(
                                b::try_expr(b::method(slot, "set", vec![lowered], span), span),
                                span,
                            ));
                        }
                        if let p::Expr::Name(name) = &*field.target {
                            let ty = class
                                .class_variables
                                .get(name.id.as_str())
                                .ok_or("class field type is missing")?;
                            self.variables.insert(name.id.to_string(), ty.clone());
                            self.cells.insert(name.id.to_string());
                            self.protected_locals.remove(name.id.as_str());
                            body.push(b::binding(
                                &format!("py_v_{}", name.id),
                                None,
                                Some(b::method(
                                    self.class_field_slot(&class.name, name.id.as_str(), span)?,
                                    "clone",
                                    vec![],
                                    span,
                                )),
                                span,
                            ));
                        }
                    }
                    p::Stmt::FunctionDef(_) | p::Stmt::AsyncFunctionDef(_) => {
                        let function = super::function_definition(item)
                            .ok_or("class method definition is missing")?;
                        let method = own_class_methods(&class)
                            .into_iter()
                            .find(|method| method.definition.range == function.range)
                            .ok_or("method metadata is missing")?;
                        for argument in function
                            .args
                            .posonlyargs
                            .iter()
                            .chain(&function.args.args)
                            .chain(&function.args.kwonlyargs)
                        {
                            if let Some(value) = &argument.default {
                                let lowered = self.expression(value)?;
                                let ty = method
                                    .signature
                                    .parameters
                                    .iter()
                                    .find(|(name, _)| name == argument.def.arg.as_str())
                                    .ok_or("method parameter metadata is missing")?
                                    .1
                                    .clone();
                                let lowered = self.coerce(
                                    lowered,
                                    &self.kind(value)?,
                                    &ty,
                                    self.span(&**value),
                                )?;
                                let slot = self.class_default_slot(
                                    &class.name,
                                    &method.name,
                                    argument.def.arg.as_str(),
                                    span,
                                )?;
                                body.push(b::stmt(
                                    b::try_expr(b::method(slot, "set", vec![lowered], span), span),
                                    span,
                                ));
                            }
                        }
                    }
                    _ => {}
                }
            }
            let token = b::call(
                "pyrustc_runtime::ClassToken::new",
                vec![b::lit_str(&self.class_display_name(&class.name), span)],
                span,
            );
            let token = if let Some(epoch) = self.module_epoch_for_symbol(&class.name, span)? {
                b::method(
                    token,
                    "with_module_epoch",
                    vec![b::call("Some", vec![epoch], span)],
                    span,
                )
            } else {
                b::call("pyrustc_runtime::class_token_epoch", vec![token], span)
            };
            let dependencies = class
                .mro
                .iter()
                .skip(1)
                .filter_map(|ancestor| self.module_epoch_for_symbol(ancestor, span).transpose())
                .collect::<Result<Vec<_>, _>>()?;
            let dependencies = b::call(
                "Vec::from",
                vec![b::expr(r::ExprKind::Array(dependencies.into()), span)],
                span,
            );
            let token = b::method(token, "with_dependency_epochs", vec![dependencies], span);
            body.push(b::stmt(
                b::try_expr(
                    b::method(
                        self.class_token_slot(&class.name, span)?,
                        "set",
                        vec![token],
                        span,
                    ),
                    span,
                ),
                span,
            ));
            Ok(vec![b::stmt(
                b::block_expr(std::mem::take(&mut body), None, span),
                span,
            )])
        })();
        self.variables = previous_variables;
        self.cells = previous_cells;
        self.protected_locals = previous_protected;
        lowered
    }

    fn read_class_token(&self, name: &str, span: Span) -> Result<Box<r::Expr>, String> {
        Ok(b::try_expr(
            b::call(
                "pyrustc_runtime::read_class",
                vec![
                    b::borrow(self.class_token_slot(name, span)?, span),
                    b::lit_str(&self.class_display_name(name), span),
                ],
                span,
            ),
            span,
        ))
    }

    fn class_field_defaults(
        &self,
        class: &str,
        field: &str,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let mut values = Vec::new();
        for ancestor in &self.program.classes[class].mro {
            if self.program.classes[ancestor].fields.contains_key(field) {
                values.push(b::borrow(
                    self.class_field_slot(ancestor, field, span)?,
                    span,
                ));
            }
        }
        Ok(b::borrow(
            b::expr(r::ExprKind::Array(values.into()), span),
            span,
        ))
    }

    pub(super) fn class_expression(
        &mut self,
        expression: &p::Expr,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let span = self.span(expression);
        if let p::Expr::Name(name) = expression {
            if self
                .program
                .exception_classes
                .contains_key(name.id.as_str())
            {
                return self.custom_exception_type(name.id.as_str(), span).map(Some);
            }
            if crate::frontend::is_exception_type_name(name.id.as_str()) {
                let kind = if matches!(
                    name.id.as_str(),
                    "OSError" | "EnvironmentError" | "WindowsError"
                ) {
                    "IOError"
                } else {
                    name.id.as_str()
                };
                return Ok(Some(b::call(
                    "pyrustc_runtime::ExceptionType::new",
                    vec![b::name(
                        &format!("pyrustc_runtime::ErrorKind::{kind}"),
                        span,
                    )],
                    span,
                )));
            }
            if self.program.classes.contains_key(name.id.as_str()) {
                return self.read_class_token(name.id.as_str(), span).map(Some);
            }
        }
        let p::Expr::Attribute(attribute) = expression else {
            return Ok(None);
        };
        let Some(receiver_type) = self.program.expression_type(&attribute.value).cloned() else {
            return Ok(None);
        };
        let field = attribute.attr.as_str();
        if matches!(&*attribute.value,p::Expr::Call(proxy) if matches!(&*proxy.func,p::Expr::Name(name) if name.id.as_str()=="super"))
            && matches!(&receiver_type,Type::Class(class) if self.program.classes[class].properties.contains_key(field))
        {
            let lexical = self.lexical_class_method(attribute)?;
            let receiver = local_name(self, &lexical.signature.parameters[0].0, span);
            let expected = self.kind(expression)?;
            return self
                .map_class_cases(
                    receiver,
                    &self.class_cases(&lexical.owner),
                    span,
                    &mut |actual, receiver| {
                        let mro = &self.program.classes[actual].mro;
                        let owner = mro
                            .iter()
                            .position(|owner| owner == &lexical.owner)
                            .ok_or("super owner missing from concrete MRO")?;
                        let property = mro
                            .iter()
                            .skip(owner + 1)
                            .find_map(|ancestor| {
                                self.program.classes[ancestor].own_properties.get(field)
                            })
                            .ok_or_else(|| format!("super has no property {field}"))?;
                        self.invoke_class_method(
                            &property.getter,
                            actual,
                            receiver,
                            &[],
                            &expected,
                            span,
                        )
                    },
                )
                .map(Some);
        }
        if field == "__name__" && matches!(receiver_type, Type::ClassObject(_) | Type::ErrorType) {
            let receiver = self.expression(&attribute.value)?;
            return Ok(Some(b::try_expr(
                b::method(receiver, "checked_name", vec![], span),
                span,
            )));
        }
        match receiver_type {
            Type::Class(class) => {
                if self.program.classes[&class].methods.contains_key(field) {
                    return self.bound_class_method(attribute, &class, false).map(Some);
                }
                let receiver = self.expression(&attribute.value)?;
                self.class_attribute_value(receiver, &Type::Class(class), field, span)
                    .map(Some)
            }
            Type::ClassObject(class) => {
                if self.program.classes[&class].methods.contains_key(field) {
                    return self.bound_class_method(attribute, &class, true).map(Some);
                }
                let receiver = self.expression(&attribute.value)?;
                self.class_attribute_value(receiver, &Type::ClassObject(class), field, span)
                    .map(Some)
            }
            _ => Ok(None),
        }
    }

    pub(super) fn class_length(
        &self,
        receiver: Box<r::Expr>,
        receiver_type: &Type,
        span: Span,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let Type::Class(class) = receiver_type else {
            return Ok(None);
        };
        let length = self.map_class_cases(
            receiver,
            &self.class_cases(class),
            span,
            &mut |actual, receiver| {
                let method = self.program.classes[actual]
                    .methods
                    .get("__len__")
                    .ok_or_else(|| {
                        format!(
                            "class {} has no __len__ method",
                            self.class_display_name(actual)
                        )
                    })?;
                self.invoke_class_method(method, actual, receiver, &[], &Type::Int, span)
            },
        )?;
        Ok(Some(b::try_expr(
            b::call("pyrustc_runtime::validate_length", vec![length], span),
            span,
        )))
    }

    pub(super) fn class_attribute_value(
        &mut self,
        receiver: Box<r::Expr>,
        receiver_type: &Type,
        field: &str,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let receiver_name = self.temporary();
        let original_receiver = receiver;
        let receiver = b::method(b::name(&receiver_name, span), "clone", vec![], span);
        let result_type = match receiver_type {
            Type::Class(class) if self.program.classes[class].properties.contains_key(field) => {
                self.method_result_type(&self.program.classes[class].properties[field].getter)
            }
            Type::Class(class) | Type::ClassObject(class) => self.program.classes[class]
                .fields
                .get(field)
                .cloned()
                .ok_or_else(|| format!("class field {field} has no checked type"))?,
            _ => return Err("attribute receiver is not a native class".into()),
        };
        let result = match receiver_type {
            Type::Class(class) => self.map_class_cases(
                receiver,
                &self.class_cases(class),
                span,
                &mut |actual, receiver| {
                    if let Some(property) = self.program.classes[actual].properties.get(field) {
                        let expected = self.method_result_type(
                            &self.program.classes[class].properties[field].getter,
                        );
                        return self.invoke_class_method(
                            &property.getter,
                            actual,
                            receiver,
                            &[],
                            &expected,
                            span,
                        );
                    }
                    Ok(b::try_expr(
                        b::call(
                            "pyrustc_runtime::read_object_field",
                            vec![
                                b::borrow(object_field(receiver, field, span), span),
                                self.class_field_defaults(actual, field, span)?,
                                b::lit_str(&self.class_display_name(actual), span),
                                b::lit_str(field, span),
                            ],
                            span,
                        ),
                        span,
                    ))
                },
            ),
            Type::ClassObject(class) => {
                self.map_class_object_cases(receiver, class, span, &mut |actual| {
                    Ok(b::try_expr(
                        b::call(
                            "pyrustc_runtime::read_class_field",
                            vec![
                                self.class_field_defaults(actual, field, span)?,
                                b::lit_str(&self.class_display_name(actual), span),
                                b::lit_str(field, span),
                            ],
                            span,
                        ),
                        span,
                    ))
                })
            }
            _ => Err("attribute receiver is not a native class".to_owned()),
        }?;
        let result = self.attribute_lookup_context(
            result,
            &result_type,
            b::name(&receiver_name, span),
            receiver_type,
            b::lit_str(field, span),
            span,
        )?;
        Ok(b::block_expr(
            vec![b::binding(
                &receiver_name,
                None,
                Some(original_receiver),
                span,
            )],
            Some(result),
            span,
        ))
    }

    fn attribute_lookup_context(
        &self,
        expression: Box<r::Expr>,
        result_type: &Type,
        receiver: Box<r::Expr>,
        receiver_type: &Type,
        name: Box<r::Expr>,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let mut closure = method_closure(
            "py_attribute_arguments",
            self.native_type(&Type::None, span)?,
            self.result_type(result_type, span)?,
            b::block_expr(vec![], Some(b::call("Ok", vec![expression], span)), span),
            span,
        );
        if let r::ExprKind::Closure(value) = &mut closure.kind {
            value.capture_clause = r::CaptureBy::Ref;
        }
        let result = b::expr(r::ExprKind::Call(closure, vec![b::unit(span)].into()), span);
        let helper = if receiver_type.is_thread_safe_in(&self.program.classes) {
            "pyrustc_runtime::attribute_context_send"
        } else {
            "pyrustc_runtime::attribute_context_local"
        };
        Ok(b::try_expr(
            b::call(helper, vec![result, b::borrow(receiver, span), name], span),
            span,
        ))
    }

    pub(super) fn class_attribute_store(
        &mut self,
        receiver: Box<r::Expr>,
        receiver_type: &Type,
        field: &str,
        value: Box<r::Expr>,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let receiver_name = self.temporary();
        let value_name = self.temporary();
        let prefix = vec![
            b::binding(&receiver_name, None, Some(receiver), span),
            b::binding(&value_name, None, Some(value), span),
        ];
        let result = match receiver_type {
            Type::Class(class) => self.map_class_cases(
                b::name(&receiver_name, span),
                &self.class_cases(class),
                span,
                &mut |_actual, receiver| {
                    if let Some(property) = self.program.classes[_actual].properties.get(field) {
                        let setter = property
                            .setter
                            .as_ref()
                            .ok_or_else(|| format!("property {field:?} is read-only"))?;
                        let argument = ClassArgument {
                            dynamic: false,
                            keyword: None,
                            name: value_name.clone(),
                            ty: self.method_result_type(
                                &self.program.classes[class].properties[field].getter,
                            ),
                        };
                        return self.invoke_class_method(
                            setter,
                            _actual,
                            receiver,
                            &[argument],
                            &Type::None,
                            span,
                        );
                    }
                    Ok(b::try_expr(
                        b::method(
                            object_field(receiver, field, span),
                            "set",
                            vec![b::method(b::name(&value_name, span), "clone", vec![], span)],
                            span,
                        ),
                        span,
                    ))
                },
            )?,
            Type::ClassObject(class) => self.map_class_object_cases(
                b::name(&receiver_name, span),
                class,
                span,
                &mut |actual| {
                    Ok(b::try_expr(
                        b::method(
                            self.class_field_slot(actual, field, span)?,
                            "set",
                            vec![b::method(b::name(&value_name, span), "clone", vec![], span)],
                            span,
                        ),
                        span,
                    ))
                },
            )?,
            _ => return Err("attribute receiver is not a native class".to_owned()),
        };
        Ok(b::block_expr(prefix, Some(result), span))
    }

    pub(super) fn class_store(
        &mut self,
        target: &p::Expr,
        value: Box<r::Expr>,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let p::Expr::Attribute(attribute) = target else {
            return Ok(None);
        };
        let span = self.span(target);
        let ty = self.kind(&attribute.value)?;
        if !matches!(ty, Type::Class(_) | Type::ClassObject(_)) {
            return Ok(None);
        }
        let receiver = self.expression(&attribute.value)?;
        let value_name = self.temporary();
        let result = self.class_attribute_store(
            receiver,
            &ty,
            attribute.attr.as_str(),
            b::name(&value_name, span),
            span,
        )?;
        Ok(Some(b::block_expr(
            vec![b::binding(&value_name, None, Some(value), span)],
            Some(result),
            span,
        )))
    }

    pub(super) fn class_call(
        &mut self,
        call: &p::ExprCall,
    ) -> Result<Option<Box<r::Expr>>, String> {
        if let Some(value) = self.class_reflection_call(call)? {
            return Ok(Some(value));
        }
        let span = self.span(call);
        if let Some(Type::ClassObject(class)) = self.program.expression_type(&call.func).cloned() {
            let token = self.expression(&call.func)?;
            let token_name = self.temporary();
            let mut prefix = vec![b::binding(&token_name, None, Some(token), span)];
            prefix.push(b::stmt(
                b::try_expr(
                    b::method(b::name(&token_name, span), "ensure_current", vec![], span),
                    span,
                ),
                span,
            ));
            let arguments = self.class_arguments(call, &mut prefix)?;
            let result = if matches!(&*call.func, p::Expr::Name(name) if self.program.classes.contains_key(name.id.as_str()))
            {
                self.construct_class(&class, &class, &arguments, span)?
            } else {
                self.map_class_object_cases(
                    b::name(&token_name, span),
                    &class,
                    span,
                    &mut |actual| {
                        Ok(self
                            .construct_class(actual, &class, &arguments, span)
                            .unwrap_or_else(|error| {
                                b::try_expr(
                                    b::call(
                                        "pyrustc_runtime::class_type_error",
                                        vec![b::lit_str(&error, span)],
                                        span,
                                    ),
                                    span,
                                )
                            }))
                    },
                )?
            };
            return Ok(Some(b::block_expr(prefix, Some(result), span)));
        }
        let p::Expr::Attribute(attribute) = &*call.func else {
            if matches!(&*call.func, p::Expr::Name(name) if name.id.as_str() == "super") {
                return Err(self.error(call, "a super proxy must directly qualify a method call"));
            }
            return Ok(None);
        };
        if matches!(&*attribute.value, p::Expr::Call(proxy) if matches!(&*proxy.func, p::Expr::Name(name) if name.id.as_str() == "super"))
        {
            return self
                .super_method_call(call, attribute.attr.as_str())
                .map(Some);
        }
        let Some(receiver_type) = self.program.expression_type(&attribute.value).cloned() else {
            return Ok(None);
        };
        let class = match &receiver_type {
            Type::Class(name) | Type::ClassObject(name) => name.clone(),
            _ => return Ok(None),
        };
        let method = attribute.attr.as_str();
        if self.program.classes[&class].properties.contains_key(method) {
            return self.invoke_callable(call).map(Some);
        }
        if !self.program.classes[&class].methods.contains_key(method) {
            return Ok(None);
        }
        let receiver = self.expression(&attribute.value)?;
        let receiver_name = self.temporary();
        let mut prefix =
            self.traced_binding(&receiver_name, None, receiver, &receiver_type, span)?;
        // Attribute lookup precedes call arguments, including a failed lookup
        // on an escaped object from an invalidated module generation.
        let lookup = if matches!(receiver_type, Type::ClassObject(_)) {
            self.map_class_object_cases(
                b::method(b::name(&receiver_name, span), "clone", vec![], span),
                &class,
                span,
                &mut |actual| {
                    Ok(b::block_expr(
                        self.method_epoch_guard(
                            &self.program.classes[actual].methods[method],
                            span,
                        )?,
                        Some(b::unit(span)),
                        span,
                    ))
                },
            )?
        } else {
            self.map_class_cases(
                b::method(b::name(&receiver_name, span), "clone", vec![], span),
                &self.class_cases(&class),
                span,
                &mut |actual, value| {
                    let mut statements = vec![b::stmt(b::call("drop", vec![value], span), span)];
                    statements.extend(
                        self.method_epoch_guard(
                            &self.program.classes[actual].methods[method],
                            span,
                        )?,
                    );
                    Ok(b::block_expr(statements, Some(b::unit(span)), span))
                },
            )?
        };
        prefix.push(b::stmt(lookup, span));
        let arguments = self.class_arguments(call, &mut prefix)?;
        let result_type = self.kind(&p::Expr::Call(call.clone()))?;
        let result = if matches!(receiver_type, Type::ClassObject(_)) {
            self.map_class_object_cases(
                b::name(&receiver_name, span),
                &class,
                span,
                &mut |actual| {
                    let selected = &self.program.classes[actual].methods[method];
                    self.invoke_unbound_method(selected, actual, &arguments, &result_type, span)
                },
            )?
        } else {
            self.map_class_cases(
                b::name(&receiver_name, span),
                &self.class_cases(&class),
                span,
                &mut |actual, receiver| {
                    let selected = &self.program.classes[actual].methods[method];
                    self.invoke_class_method(
                        selected,
                        actual,
                        receiver,
                        &arguments,
                        &result_type,
                        span,
                    )
                },
            )?
        };
        let result_name = "py_method_call_result";
        prefix.push(b::binding(
            result_name,
            Some(self.native_type(&result_type, span)?),
            Some(result),
            span,
        ));
        Ok(Some(b::block_expr(
            prefix,
            Some(b::name(result_name, span)),
            span,
        )))
    }

    fn class_reflection_call(
        &mut self,
        call: &p::ExprCall,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let p::Expr::Name(function) = &*call.func else {
            return Ok(None);
        };
        let builtin = function.id.as_str();
        if !matches!(builtin, "type" | "getattr" | "hasattr" | "setattr")
            || self.program.functions.contains_key(builtin)
            || self.program.globals.contains_key(builtin)
            || self.variables.contains_key(builtin)
        {
            return Ok(None);
        }
        let span = self.span(call);
        let mut prefix = Vec::new();
        let arguments = self.class_arguments(call, &mut prefix)?;
        let receiver = arguments.first().ok_or("reflection requires a receiver")?;
        let value = b::method(b::name(&receiver.name, span), "clone", vec![], span);
        let result_type = self.kind(&p::Expr::Call(call.clone()))?;
        let result = if builtin == "type" {
            match &receiver.ty {
                Type::Class(class) => self.map_class_cases(
                    value,
                    &self.class_cases(class),
                    span,
                    &mut |actual, value| {
                        Ok(b::block_expr(
                            vec![b::stmt(b::call("drop", vec![value], span), span)],
                            Some(self.read_class_token(actual, span)?),
                            span,
                        ))
                    },
                )?,
                Type::Error | Type::ExceptionClass(_) => b::call(
                    "pyrustc_runtime::ExceptionType::from_error",
                    vec![b::borrow(value, span)],
                    span,
                ),
                _ => {
                    return Err(self.error(
                        call,
                        "type reflection requires a class instance or exception",
                    ));
                }
            }
        } else {
            let name = arguments
                .get(1)
                .ok_or("attribute reflection requires a name")?;
            let literal = call.args.get(1).and_then(|value| match value {
                p::Expr::Constant(value) => match &value.value {
                    p::Constant::Str(value) => Some(value.as_str()),
                    _ => None,
                },
                _ => None,
            });
            let default = arguments.get(2);
            match &receiver.ty {
                Type::Class(class) => self.map_class_cases(
                    value,
                    &self.class_cases(class),
                    span,
                    &mut |actual, value| {
                        self.reflect_concrete_attributes(
                            builtin,
                            actual,
                            false,
                            value,
                            &name.name,
                            literal,
                            default,
                            &result_type,
                            span,
                        )
                    },
                )?,
                Type::ClassObject(class) => {
                    let token = "py_reflected_class_token";
                    let selected = self.map_class_object_cases(
                        b::method(b::name(token, span), "clone", vec![], span),
                        class,
                        span,
                        &mut |actual| {
                            self.reflect_concrete_attributes(
                                builtin,
                                actual,
                                true,
                                b::method(b::name(token, span), "clone", vec![], span),
                                &name.name,
                                literal,
                                default,
                                &result_type,
                                span,
                            )
                        },
                    )?;
                    b::block_expr(
                        vec![b::binding(token, None, Some(value), span)],
                        Some(selected),
                        span,
                    )
                }
                Type::ErrorType => {
                    let fallback = self.reflection_missing(
                        builtin,
                        "exception type",
                        &name.name,
                        default,
                        &result_type,
                        span,
                    )?;
                    if literal.is_some_and(|name| name != "__name__") {
                        fallback
                    } else {
                        let present = if builtin == "hasattr" {
                            b::lit_bool(true, span)
                        } else {
                            self.coerce(
                                b::try_expr(b::method(value, "checked_name", vec![], span), span),
                                &Type::Str,
                                &result_type,
                                span,
                            )?
                        };
                        conditional(
                            attribute_name_test(&name.name, "__name__", span),
                            present,
                            fallback,
                            span,
                        )
                    }
                }
                _ => {
                    return Err(self.error(
                        call,
                        "attribute reflection requires a declared class schema",
                    ));
                }
            }
        };
        let result = if builtin == "getattr" && arguments.len() == 2 {
            self.attribute_lookup_context(
                result,
                &result_type,
                b::name(&receiver.name, span),
                &receiver.ty,
                b::borrow(b::name(&arguments[1].name, span), span),
                span,
            )?
        } else {
            result
        };
        let result_name = "py_reflection_result";
        prefix.push(b::binding(
            result_name,
            Some(self.native_type(&result_type, span)?),
            Some(result),
            span,
        ));
        Ok(Some(b::block_expr(
            prefix,
            Some(b::name(result_name, span)),
            span,
        )))
    }

    fn reflection_missing(
        &self,
        builtin: &str,
        class: &str,
        name: &str,
        default: Option<&ClassArgument>,
        result_type: &Type,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        if builtin == "hasattr" {
            return Ok(b::lit_bool(false, span));
        }
        if builtin == "getattr" {
            if let Some(default) = default {
                return self.coerce(
                    b::method(b::name(&default.name, span), "clone", vec![], span),
                    &default.ty,
                    result_type,
                    span,
                );
            }
        }
        Ok(b::try_expr(
            b::call(
                "pyrustc_runtime::attribute_error",
                vec![
                    b::lit_str(&self.class_display_name(class), span),
                    b::borrow(b::name(name, span), span),
                ],
                span,
            ),
            span,
        ))
    }

    fn reflect_concrete_attributes(
        &self,
        builtin: &str,
        actual: &str,
        class_object: bool,
        receiver: Box<r::Expr>,
        name: &str,
        literal: Option<&str>,
        argument: Option<&ClassArgument>,
        result_type: &Type,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let info = &self.program.classes[actual];
        let fields = if class_object {
            &info.class_variables
        } else {
            &info.fields
        };
        let mut names = fields.keys().cloned().collect::<BTreeSet<_>>();
        if !class_object {
            names.extend(
                info.properties
                    .iter()
                    .filter(|(_, property)| builtin != "setattr" || property.setter.is_some())
                    .map(|(name, _)| name.clone()),
            );
        }
        if builtin != "setattr" {
            names.extend(info.methods.keys().cloned());
            if class_object {
                names.insert("__name__".to_owned());
            }
        }
        if let Some(literal) = literal {
            names.retain(|name| name == literal);
        }
        let value = "py_reflected_object";
        let fallback =
            self.reflection_missing(builtin, actual, name, argument, result_type, span)?;
        let mut result = fallback.clone();
        for field in names.iter().rev() {
            let receiver = b::method(b::name(value, span), "clone", vec![], span);
            let selected = if builtin == "setattr" {
                let argument = argument.ok_or("setattr requires a value")?;
                let property = if class_object {
                    None
                } else {
                    info.properties.get(field)
                };
                let expected = if let Some(property) = property {
                    &property
                        .setter
                        .as_ref()
                        .ok_or("property is read-only")?
                        .signature
                        .parameters[1]
                        .1
                } else {
                    &fields[field]
                };
                let input = b::method(b::name(&argument.name, span), "clone", vec![], span);
                let converted =
                    if expected.accepts(&argument.ty) || self.class_accepts(expected, &argument.ty)
                    {
                        Some(self.coerce(input, &argument.ty, expected, span)?)
                    } else if let Type::Union(items) = &argument.ty {
                        if items.iter().any(|item| {
                            expected.accepts(item) || self.class_accepts(expected, item)
                        }) {
                            Some(self.project(input, &argument.ty, expected, span)?)
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                let mismatch = b::try_expr(
                    b::call(
                        "pyrustc_runtime::class_type_error",
                        vec![b::lit_str(
                            &format!(
                                "attribute {field:?} requires {expected}, received {}",
                                argument.ty
                            ),
                            span,
                        )],
                        span,
                    ),
                    span,
                );
                if let Some(converted) = converted {
                    let store = if let Some(property) = property {
                        let name = "py_property_set_value";
                        let argument = ClassArgument {
                            dynamic: false,
                            keyword: None,
                            name: name.to_owned(),
                            ty: expected.clone(),
                        };
                        let call = self.invoke_class_method(
                            property.setter.as_ref().unwrap(),
                            actual,
                            receiver,
                            &[argument],
                            &Type::None,
                            span,
                        )?;
                        b::block_expr(
                            vec![b::binding(
                                name,
                                Some(self.native_type(expected, span)?),
                                Some(converted),
                                span,
                            )],
                            Some(call),
                            span,
                        )
                    } else {
                        let destination = if class_object {
                            self.class_field_slot(actual, field, span)?
                        } else {
                            object_field(receiver, field, span)
                        };
                        b::try_expr(b::method(destination, "set", vec![converted], span), span)
                    };
                    if expected.accepts(&argument.ty) || self.class_accepts(expected, &argument.ty)
                    {
                        store
                    } else {
                        conditional(
                            self.variant_test(
                                b::method(b::name(&argument.name, span), "clone", vec![], span),
                                &argument.ty,
                                expected,
                                span,
                            )?,
                            store,
                            mismatch,
                            span,
                        )
                    }
                } else {
                    mismatch
                }
            } else if !class_object && info.properties.contains_key(field) {
                let getter = &info.properties[field].getter;
                let getter_type = self.method_result_type(getter);
                let output_type = if builtin == "hasattr" {
                    &getter_type
                } else {
                    result_type
                };
                let getter =
                    self.invoke_class_method(getter, actual, receiver, &[], output_type, span)?;
                let mut closure = method_closure(
                    "py_property_arguments",
                    self.native_type(&Type::None, span)?,
                    self.result_type(output_type, span)?,
                    b::block_expr(vec![], Some(b::call("Ok", vec![getter], span)), span),
                    span,
                );
                if let r::ExprKind::Closure(value) = &mut closure.kind {
                    value.capture_clause = r::CaptureBy::Ref;
                }
                let result = b::expr(r::ExprKind::Call(closure, vec![b::unit(span)].into()), span);
                if builtin == "hasattr" {
                    b::try_expr(
                        b::call("pyrustc_runtime::has_attribute_result", vec![result], span),
                        span,
                    )
                } else if argument.is_some() {
                    b::try_expr(
                        b::call(
                            "pyrustc_runtime::attribute_result_or",
                            vec![result, fallback.clone()],
                            span,
                        ),
                        span,
                    )
                } else {
                    b::try_expr(result, span)
                }
            } else if let Some(field_type) = fields.get(field) {
                let defaults = self.class_field_defaults(actual, field, span)?;
                let present = b::try_expr(
                    if class_object {
                        b::call(
                            "pyrustc_runtime::class_has_field",
                            vec![defaults.clone()],
                            span,
                        )
                    } else {
                        b::call(
                            "pyrustc_runtime::object_has_field",
                            vec![
                                b::borrow(object_field(receiver.clone(), field, span), span),
                                defaults.clone(),
                            ],
                            span,
                        )
                    },
                    span,
                );
                if builtin == "hasattr" {
                    present
                } else {
                    let read = b::try_expr(
                        if class_object {
                            b::call(
                                "pyrustc_runtime::read_class_field",
                                vec![
                                    defaults,
                                    b::lit_str(&self.class_display_name(actual), span),
                                    b::lit_str(field, span),
                                ],
                                span,
                            )
                        } else {
                            b::call(
                                "pyrustc_runtime::read_object_field",
                                vec![
                                    b::borrow(object_field(receiver, field, span), span),
                                    defaults,
                                    b::lit_str(&self.class_display_name(actual), span),
                                    b::lit_str(field, span),
                                ],
                                span,
                            )
                        },
                        span,
                    );
                    conditional(
                        present,
                        self.coerce(read, field_type, result_type, span)?,
                        fallback.clone(),
                        span,
                    )
                }
            } else if builtin == "hasattr" {
                b::lit_bool(true, span)
            } else if field == "__name__" && class_object {
                self.coerce(
                    b::try_expr(b::method(receiver, "checked_name", vec![], span), span),
                    &Type::Str,
                    result_type,
                    span,
                )?
            } else {
                let method = &info.methods[field];
                let skip = match method.kind {
                    MethodKind::Instance => usize::from(!class_object),
                    MethodKind::Class => 1,
                    MethodKind::Static => 0,
                };
                let method_type = Type::Function(
                    method.signature.parameters[skip..]
                        .iter()
                        .map(|(_, ty)| ty.clone())
                        .collect(),
                    Box::new(self.method_result_type(method)),
                );
                let receiver = if class_object {
                    receiver
                } else {
                    self.inject_concrete_class(receiver, actual, actual, span)?
                };
                self.coerce(
                    self.bound_class_method_value(receiver, actual, field, class_object, span)?,
                    &method_type,
                    result_type,
                    span,
                )?
            };
            result = conditional(
                attribute_name_test(name, field, span),
                selected,
                result,
                span,
            );
        }
        Ok(b::block_expr(
            vec![b::binding(value, None, Some(receiver), span)],
            Some(result),
            span,
        ))
    }

    fn construct_class(
        &self,
        actual: &str,
        result_class: &str,
        arguments: &[ClassArgument],
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let info = &self.program.classes[actual];
        let object_name = "py_constructed_object";
        let fields = info
            .fields
            .keys()
            .map(|name| r::ExprField {
                attrs: Default::default(),
                id: r::DUMMY_NODE_ID,
                span,
                ident: Ident::new(Symbol::intern(&field_name(name)), span),
                expr: b::call("pyrustc_runtime::Cell::graph_new", vec![], span),
                is_shorthand: false,
                is_placeholder: false,
            })
            .collect();
        let data = b::expr(
            r::ExprKind::Struct(Box::new(r::StructExpr {
                qself: None,
                path: b::path(&data_name(actual), span),
                fields,
                rest: r::StructRest::None,
            })),
            span,
        );
        let object = b::call(
            "pyrustc_runtime::Object::new_with_class",
            vec![self.read_class_token(actual, span)?, data],
            span,
        );
        let mut body = vec![b::binding(
            object_name,
            Some(self.concrete_class_type(actual, span)),
            Some(object),
            span,
        )];
        body.extend(self.object_callbacks(actual, object_name, span)?);
        if let Some(initializer) = info.methods.get("__init__") {
            let object = b::method(b::name(object_name, span), "clone", vec![], span);
            body.push(b::stmt(
                self.invoke_class_method(
                    initializer,
                    actual,
                    object,
                    arguments,
                    &Type::None,
                    span,
                )?,
                span,
            ));
        } else if arguments.iter().any(|argument| argument.dynamic) {
            let evaluated = evaluated_class_arguments(arguments);
            body.push(b::stmt(
                self.validate_dynamic_arguments(&[], None, &evaluated, span)?,
                span,
            ));
        } else if !arguments.is_empty() {
            return Err(format!(
                "class {} has no constructor accepting arguments",
                self.class_display_name(actual)
            ));
        }
        let result =
            self.inject_concrete_class(b::name(object_name, span), actual, result_class, span)?;
        Ok(b::block_expr(body, Some(result), span))
    }

    fn class_arguments(
        &mut self,
        call: &p::ExprCall,
        prefix: &mut Vec<r::Stmt>,
    ) -> Result<Vec<ClassArgument>, String> {
        let evaluated = self.evaluate_call_arguments(call)?;
        prefix.extend(evaluated.statements);
        let mut arguments = evaluated
            .positional
            .into_iter()
            .map(|argument| ClassArgument {
                dynamic: false,
                keyword: None,
                name: argument.name,
                ty: argument.ty,
            })
            .collect::<Vec<_>>();
        for name in evaluated.keyword_order {
            let argument = &evaluated.keywords[&name];
            arguments.push(ClassArgument {
                dynamic: false,
                keyword: Some(name),
                name: argument.name.clone(),
                ty: argument.ty.clone(),
            });
        }
        if let Some(argument) = evaluated.dynamic_pack {
            arguments.push(ClassArgument {
                dynamic: true,
                keyword: None,
                name: argument.name,
                ty: argument.ty,
            });
        }
        Ok(arguments)
    }

    fn method_arguments(
        &self,
        method: &MethodInfo,
        explicit: &[ClassArgument],
        skip: usize,
        span: Span,
    ) -> Result<Vec<Box<r::Expr>>, String> {
        let evaluated = evaluated_class_arguments(explicit);
        self.bind_checked_arguments(
            &method.signature.parameters[skip..],
            self.program
                .call_layouts
                .get(&format!("{}::{}", method.owner, method.name)),
            &evaluated,
            span,
            |parameter, _ty| {
                if method.defaults.contains_key(parameter) {
                    Ok(b::try_expr(
                        b::method(
                            self.class_default_slot(&method.owner, &method.name, parameter, span)?,
                            "get",
                            vec![],
                            span,
                        ),
                        span,
                    ))
                } else {
                    Err(format!(
                        "method {} requires argument {parameter}",
                        method.name
                    ))
                }
            },
        )
    }

    fn invoke_class_method(
        &self,
        method: &MethodInfo,
        actual: &str,
        receiver: Box<r::Expr>,
        arguments: &[ClassArgument],
        result_type: &Type,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let skip = usize::from(method.kind != MethodKind::Static);
        let validation = self.validate_dynamic_arguments(
            &method.signature.parameters[skip..],
            self.program
                .call_layouts
                .get(&format!("{}::{}", method.owner, method.name)),
            &evaluated_class_arguments(arguments),
            span,
        )?;
        let mut arguments = self.method_arguments(method, arguments, skip, span)?;
        match method.kind {
            MethodKind::Instance => arguments.insert(
                0,
                self.inject_concrete_class(receiver, actual, &method.owner, span)?,
            ),
            MethodKind::Class => arguments.insert(0, self.read_class_token(actual, span)?),
            MethodKind::Static => {}
        }
        arguments.push(b::borrow(b::name("py_ctx", span), span));
        let result = b::try_expr(
            b::call(&method_name(&method.owner, &method.name), arguments, span),
            span,
        );
        let result = self.coerce(result, &self.method_result_type(method), result_type, span)?;
        let mut prefix = vec![b::stmt(validation, span)];
        prefix.extend(self.method_epoch_guard(method, span)?);
        Ok(b::block_expr(prefix, Some(result), span))
    }

    fn invoke_unbound_method(
        &self,
        method: &MethodInfo,
        actual: &str,
        arguments: &[ClassArgument],
        result_type: &Type,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let skip = usize::from(method.kind == MethodKind::Class);
        let validation = self.validate_dynamic_arguments(
            &method.signature.parameters[skip..],
            self.program
                .call_layouts
                .get(&format!("{}::{}", method.owner, method.name)),
            &evaluated_class_arguments(arguments),
            span,
        )?;
        let mut arguments = self.method_arguments(method, arguments, skip, span)?;
        if method.kind == MethodKind::Class {
            arguments.insert(0, self.read_class_token(actual, span)?);
        }
        arguments.push(b::borrow(b::name("py_ctx", span), span));
        let result = b::try_expr(
            b::call(&method_name(&method.owner, &method.name), arguments, span),
            span,
        );
        let result = self.coerce(result, &self.method_result_type(method), result_type, span)?;
        let mut prefix = vec![b::stmt(validation, span)];
        prefix.extend(self.method_epoch_guard(method, span)?);
        Ok(b::block_expr(prefix, Some(result), span))
    }

    fn super_method_call(
        &mut self,
        call: &p::ExprCall,
        method_name_: &str,
    ) -> Result<Box<r::Expr>, String> {
        let span = self.span(call);
        let lexical = self.lexical_class_method(call)?;
        let receiver_parameter = &lexical.signature.parameters[0].0;
        let receiver = local_name(self, receiver_parameter, span);
        let receiver_name = self.temporary();
        let mut prefix = self.traced_binding(
            &receiver_name,
            None,
            receiver,
            &lexical.signature.parameters[0].1,
            span,
        )?;
        let arguments = self.class_arguments(call, &mut prefix)?;
        let expected = self.kind(&p::Expr::Call(call.clone()))?;
        let select = |actual: &str| -> Result<&MethodInfo, String> {
            let mro = &self.program.classes[actual].mro;
            let owner = mro
                .iter()
                .position(|owner| owner == &lexical.owner)
                .ok_or("super owner is outside the concrete class hierarchy")?;
            mro.iter()
                .skip(owner + 1)
                .find_map(|ancestor| self.program.classes[ancestor].own_methods.get(method_name_))
                .ok_or_else(|| format!("super has no method {method_name_}"))
        };
        let result = if lexical.kind == MethodKind::Class {
            self.map_class_object_cases(
                b::name(&receiver_name, span),
                &lexical.owner,
                span,
                &mut |actual| {
                    self.invoke_unbound_method(select(actual)?, actual, &arguments, &expected, span)
                },
            )?
        } else {
            self.map_class_cases(
                b::name(&receiver_name, span),
                &self.class_cases(&lexical.owner),
                span,
                &mut |actual, receiver| {
                    self.invoke_class_method(
                        select(actual)?,
                        actual,
                        receiver,
                        &arguments,
                        &expected,
                        span,
                    )
                },
            )?
        };
        Ok(b::block_expr(prefix, Some(result), span))
    }

    fn lexical_class_method(&self, node: &impl Ranged) -> Result<MethodInfo, String> {
        self.program
            .classes
            .values()
            .flat_map(own_class_methods)
            .filter(|method| {
                method.definition.start() <= node.start() && method.definition.end() >= node.end()
            })
            .min_by_key(|method| {
                u32::from(method.definition.end()) - u32::from(method.definition.start())
            })
            .cloned()
            .ok_or_else(|| self.error(node, "super has no enclosing instance method"))
    }

    fn bound_class_method(
        &mut self,
        attribute: &p::ExprAttribute,
        class: &str,
        unbound: bool,
    ) -> Result<Box<r::Expr>, String> {
        let span = self.span(attribute);
        let receiver = self.expression(&attribute.value)?;
        self.bound_class_method_value(receiver, class, attribute.attr.as_str(), unbound, span)
    }

    fn bound_class_method_value(
        &self,
        receiver: Box<r::Expr>,
        class: &str,
        field: &str,
        unbound: bool,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let method = self.program.classes[class].methods[field].clone();
        if method.kind == MethodKind::Static || unbound && method.kind == MethodKind::Instance {
            if unbound {
                return self.map_class_object_cases(receiver, class, span, &mut |actual| {
                    self.class_function_value(
                        &self.program.classes[actual].methods[field],
                        &method,
                        span,
                    )
                });
            }
            return self.map_class_cases(
                receiver,
                &self.class_cases(class),
                span,
                &mut |actual, value| {
                    Ok(b::block_expr(
                        vec![b::stmt(b::call("drop", vec![value], span), span)],
                        Some(self.class_function_value(
                            &self.program.classes[actual].methods[field],
                            &method,
                            span,
                        )?),
                        span,
                    ))
                },
            );
        }
        if method.kind == MethodKind::Class && !unbound {
            return self.map_class_cases(
                receiver,
                &self.class_cases(class),
                span,
                &mut |actual, value| {
                    Ok(b::block_expr(
                        vec![b::stmt(b::call("drop", vec![value], span), span)],
                        Some(self.bound_class_method_impl(
                            self.read_class_token(actual, span)?,
                            class,
                            field,
                            true,
                            &method,
                            span,
                        )?),
                        span,
                    ))
                },
            );
        }
        self.bound_class_method_impl(receiver, class, field, unbound, &method, span)
    }

    fn class_function_value(
        &self,
        selected: &MethodInfo,
        visible: &MethodInfo,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let owner = "py_class_function_owner";
        let token = "py_class_function_token";
        let value = self.bound_class_method_impl(
            b::method(b::name(owner, span), "clone", vec![], span),
            &selected.owner,
            &selected.name,
            true,
            visible,
            span,
        )?;
        Ok(b::block_expr(
            vec![
                b::binding(
                    owner,
                    None,
                    Some(self.read_class_token(&selected.owner, span)?),
                    span,
                ),
                b::binding(
                    token,
                    None,
                    Some(b::try_expr(
                        b::method(
                            b::name(owner, span),
                            "member_token",
                            vec![b::lit_str(&selected.name, span)],
                            span,
                        ),
                        span,
                    )),
                    span,
                ),
            ],
            Some(b::method(
                b::method(
                    value,
                    "with_identity_token",
                    vec![b::name(token, span)],
                    span,
                ),
                "with_module_epoch",
                vec![b::method(
                    b::name(owner, span),
                    "module_epoch",
                    vec![],
                    span,
                )],
                span,
            )),
            span,
        ))
    }

    fn bound_class_method_impl(
        &self,
        receiver: Box<r::Expr>,
        class: &str,
        field: &str,
        unbound: bool,
        method: &MethodInfo,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let skip = match method.kind {
            MethodKind::Instance => usize::from(!unbound),
            MethodKind::Class => 1,
            MethodKind::Static => 0,
        };
        let parameters = method.signature.parameters[skip..]
            .iter()
            .map(|(_, ty)| ty.clone())
            .collect::<Vec<_>>();
        let result_type = self.method_result_type(&method);
        let captured_name = "py_captured_method_receiver";
        let (capture, mut body) = self.weak_context(span)?;
        let mut prefix = vec![
            b::binding(&captured_name, None, Some(receiver), span),
            capture,
        ];
        let equality_token = "py_bound_equality_token";
        let equality_receiver = "py_bound_equality_receiver";
        let keyed =
            method.kind == MethodKind::Class || method.kind == MethodKind::Instance && !unbound;
        if keyed {
            prefix.push(b::binding(
                equality_receiver,
                None,
                Some(b::try_expr(
                    b::call(
                        "pyrustc_runtime::method_receiver_identity",
                        vec![b::borrow(b::name(captured_name, span), span)],
                        span,
                    ),
                    span,
                )),
                span,
            ));
            let member = |actual: &str| -> Result<Box<r::Expr>, String> {
                let selected = &self.program.classes[actual].methods[field];
                Ok(b::try_expr(
                    b::method(
                        self.read_class_token(&selected.owner, span)?,
                        "member_token",
                        vec![b::lit_str(&selected.name, span)],
                        span,
                    ),
                    span,
                ))
            };
            let token = if unbound {
                self.map_class_object_cases(
                    b::method(b::name(captured_name, span), "clone", vec![], span),
                    class,
                    span,
                    &mut |actual| member(actual),
                )?
            } else {
                self.map_class_cases(
                    b::method(b::name(captured_name, span), "clone", vec![], span),
                    &self.class_cases(class),
                    span,
                    &mut |actual, value| {
                        Ok(b::block_expr(
                            vec![b::stmt(b::call("drop", vec![value], span), span)],
                            Some(member(actual)?),
                            span,
                        ))
                    },
                )?
            };
            prefix.push(b::binding(equality_token, None, Some(token), span));
            let owner_epoch = |actual: &str| -> Result<Box<r::Expr>, String> {
                Ok(b::method(
                    self.read_class_token(
                        &self.program.classes[actual].methods[field].owner,
                        span,
                    )?,
                    "module_epoch",
                    vec![],
                    span,
                ))
            };
            let epoch = if unbound {
                self.map_class_object_cases(
                    b::method(b::name(captured_name, span), "clone", vec![], span),
                    class,
                    span,
                    &mut |actual| owner_epoch(actual),
                )?
            } else {
                self.map_class_cases(
                    b::method(b::name(captured_name, span), "clone", vec![], span),
                    &self.class_cases(class),
                    span,
                    &mut |actual, value| {
                        Ok(b::block_expr(
                            vec![b::stmt(b::call("drop", vec![value], span), span)],
                            Some(owner_epoch(actual)?),
                            span,
                        ))
                    },
                )?
            };
            prefix.push(b::binding("py_bound_method_epoch", None, Some(epoch), span));
        }
        let graph_receiver = "py_graph_bound_method_receiver";
        prefix.push(b::binding(
            graph_receiver,
            None,
            Some(b::method(
                b::name(captured_name, span),
                "clone",
                vec![],
                span,
            )),
            span,
        ));
        let arguments = parameters
            .iter()
            .enumerate()
            .map(|(index, ty)| ClassArgument {
                dynamic: false,
                keyword: None,
                name: format!("py_bound_argument_{index}"),
                ty: ty.clone(),
            })
            .collect::<Vec<_>>();
        let argument_bindings = arguments
            .iter()
            .enumerate()
            .map(|(index, argument)| {
                b::binding(
                    &argument.name,
                    None,
                    Some(tuple_field("py_method_arguments", index, span)),
                    span,
                )
            })
            .collect::<Vec<_>>();
        body.extend(argument_bindings.clone());
        let value = self.bound_method_invocation(
            captured_name,
            class,
            field,
            unbound,
            &arguments,
            &result_type,
            span,
        )?;
        let body = b::block_expr(body, Some(b::call("Ok", vec![value], span)), span);
        let closure = method_closure(
            "py_method_arguments",
            tuple_type(self, &parameters, span)?,
            self.result_type(&result_type, span)?,
            body,
            span,
        );
        let mut factory = None;
        if (unbound || Type::Class(class.to_owned()).is_thread_safe_in(&self.program.classes))
            && parameters
                .iter()
                .all(|ty| ty.is_thread_safe_in(&self.program.classes))
            && result_type.is_thread_safe_in(&self.program.classes)
        {
            let methods = self
                .class_cases(class)
                .iter()
                .map(|actual| self.program.classes[actual].methods[field].clone())
                .collect::<Vec<_>>();
            let mut lowering = self.clone();
            if let Some((captures, mut checks, mut child)) =
                lowering.thread_context_for_methods(&methods, span)?
            {
                let thread_receiver = "py_thread_bound_method_receiver";
                prefix.push(b::binding(
                    thread_receiver,
                    None,
                    Some(b::method(
                        b::name(captured_name, span),
                        "clone",
                        vec![],
                        span,
                    )),
                    span,
                ));
                prefix.extend(captures);
                checks.push(b::stmt(
                    b::try_expr(
                        b::call(
                            "pyrustc_runtime::ensure_transferable",
                            vec![b::borrow(b::name(thread_receiver, span), span)],
                            span,
                        ),
                        span,
                    ),
                    span,
                ));
                checks.push(b::binding(
                    thread_receiver,
                    None,
                    Some(b::method(
                        b::name(thread_receiver, span),
                        "clone",
                        vec![],
                        span,
                    )),
                    span,
                ));
                child.extend(argument_bindings);
                let value = self.bound_method_invocation(
                    thread_receiver,
                    class,
                    field,
                    unbound,
                    &arguments,
                    &result_type,
                    span,
                )?;
                let thread_closure = method_closure(
                    "py_method_arguments",
                    tuple_type(self, &parameters, span)?,
                    self.result_type(&result_type, span)?,
                    b::block_expr(child, Some(b::call("Ok", vec![value], span)), span),
                    span,
                );
                let callable_type = b::ty_path(
                    "pyrustc_runtime::ThreadCallable",
                    vec![
                        tuple_type(self, &parameters, span)?,
                        self.native_type(&result_type, span)?,
                    ],
                    span,
                );
                let return_type =
                    b::ty_path("pyrustc_runtime::PyResult", vec![callable_type], span);
                let mut callback = method_closure(
                    "py_bound_factory_arguments",
                    self.native_type(&Type::None, span)?,
                    return_type,
                    b::block_expr(
                        checks,
                        Some(b::call(
                            "Ok",
                            vec![b::call(
                                "pyrustc_runtime::ThreadCallable::new",
                                vec![thread_closure],
                                span,
                            )],
                            span,
                        )),
                        span,
                    ),
                    span,
                );
                if let r::ExprKind::Closure(callback) = &mut callback.kind {
                    callback.fn_decl.inputs = Default::default();
                }
                factory = Some(callback);
            }
        }
        let callable = if let Some(factory) = factory {
            b::call(
                "pyrustc_runtime::Callable::with_thread_factory",
                vec![closure, factory],
                span,
            )
        } else {
            b::call("pyrustc_runtime::Callable::new", vec![closure], span)
        };
        let callable = if keyed {
            b::method(
                callable,
                "with_equality_token",
                vec![
                    b::name(equality_receiver, span),
                    b::name(equality_token, span),
                ],
                span,
            )
        } else {
            callable
        };
        let callable = if keyed {
            b::method(
                callable,
                "with_module_epoch",
                vec![b::name("py_bound_method_epoch", span)],
                span,
            )
        } else {
            callable
        };
        let trace = method_closure(
            "py_graph_target",
            b::ty_path("pyrustc_runtime::GraphId", vec![], span),
            self.result_type(&Type::Bool, span)?,
            b::call(
                "pyrustc_runtime::PyGraph::reaches",
                vec![
                    b::borrow(b::name(graph_receiver, span), span),
                    b::name("py_graph_target", span),
                ],
                span,
            ),
            span,
        );
        let callable = b::method(callable, "with_graph_trace", vec![trace], span);
        Ok(b::block_expr(
            std::mem::take(&mut prefix),
            Some(callable),
            span,
        ))
    }

    fn bound_method_invocation(
        &self,
        captured_name: &str,
        class: &str,
        field: &str,
        unbound: bool,
        arguments: &[ClassArgument],
        result_type: &Type,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        if unbound {
            self.map_class_object_cases(
                b::method(b::name(&captured_name, span), "clone", vec![], span),
                class,
                span,
                &mut |actual| {
                    let selected = &self.program.classes[actual].methods[field];
                    self.invoke_canonical_method(
                        selected,
                        actual,
                        None,
                        arguments,
                        result_type,
                        span,
                    )
                },
            )
        } else {
            self.map_class_cases(
                b::method(b::name(&captured_name, span), "clone", vec![], span),
                &self.class_cases(class),
                span,
                &mut |actual, receiver| {
                    let selected = &self.program.classes[actual].methods[field];
                    self.invoke_canonical_method(
                        selected,
                        actual,
                        Some(receiver),
                        arguments,
                        result_type,
                        span,
                    )
                },
            )
        }
    }

    fn invoke_canonical_method(
        &self,
        method: &MethodInfo,
        actual: &str,
        receiver: Option<Box<r::Expr>>,
        arguments: &[ClassArgument],
        result_type: &Type,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let skip = match method.kind {
            MethodKind::Instance => usize::from(receiver.is_some()),
            MethodKind::Class => 1,
            MethodKind::Static => 0,
        };
        let mut values = method.signature.parameters[skip..]
            .iter()
            .zip(arguments)
            .map(|((_, expected), argument)| {
                self.coerce(
                    b::method(b::name(&argument.name, span), "clone", vec![], span),
                    &argument.ty,
                    expected,
                    span,
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        if method.kind == MethodKind::Class {
            values.insert(0, self.read_class_token(actual, span)?)
        } else if let Some(receiver) = receiver {
            if method.kind == MethodKind::Instance {
                values.insert(
                    0,
                    self.inject_concrete_class(receiver, actual, &method.owner, span)?,
                );
            }
        }
        values.push(b::borrow(b::name("py_ctx", span), span));
        let value = self.coerce(
            b::try_expr(
                b::call(&method_name(&method.owner, &method.name), values, span),
                span,
            ),
            &self.method_result_type(method),
            result_type,
            span,
        )?;
        Ok(b::block_expr(
            self.method_epoch_guard(method, span)?,
            Some(value),
            span,
        ))
    }

    fn method_epoch_guard(&self, method: &MethodInfo, span: Span) -> Result<Vec<r::Stmt>, String> {
        let epoch = b::method(
            self.read_class_token(&method.owner, span)?,
            "module_epoch",
            vec![],
            span,
        );
        Ok(vec![b::binding(
            "py_class_method_epoch_guard",
            None,
            Some(b::try_expr(
                b::call("pyrustc_runtime::enter_module_epoch", vec![epoch], span),
                span,
            )),
            span,
        )])
    }

    fn method_result_type(&self, method: &MethodInfo) -> Type {
        if self
            .program
            .async_functions
            .contains(&format!("{}::{}", method.owner, method.name))
        {
            Type::Coroutine(Box::new(method.signature.return_type.clone()))
        } else {
            method.signature.return_type.clone()
        }
    }

    fn object_callbacks(
        &self,
        class: &str,
        object: &str,
        span: Span,
    ) -> Result<Vec<r::Stmt>, String> {
        let mut statements = Vec::new();
        let reference = Box::new(r::Ty {
            id: r::DUMMY_NODE_ID,
            kind: r::TyKind::Ref(
                None,
                b::ty_path(&data_name(class), vec![], span),
                r::Mutability::Not,
            ),
            span,
        });
        let mut edges = b::lit_bool(false, span);
        for field in self.program.classes[class].fields.keys() {
            let value = b::expr(
                r::ExprKind::Field(
                    b::name("py_object_data", span),
                    Ident::new(Symbol::intern(&field_name(field)), span),
                ),
                span,
            );
            let reaches = b::try_expr(
                b::call(
                    "pyrustc_runtime::PyGraph::reaches",
                    vec![b::borrow(value, span), b::name("py_graph_target", span)],
                    span,
                ),
                span,
            );
            edges = b::binary(r::BinOpKind::Or, edges, reaches, span);
        }
        let mut trace = method_closure(
            "py_object_data",
            reference,
            self.result_type(&Type::Bool, span)?,
            b::call("Ok", vec![edges], span),
            span,
        );
        if let r::ExprKind::Closure(callback) = &mut trace.kind {
            callback.fn_decl.inputs.push(r::Param {
                attrs: Default::default(),
                ty: b::ty_path("pyrustc_runtime::GraphId", vec![], span),
                pat: b::pattern("py_graph_target", false, span),
                id: r::DUMMY_NODE_ID,
                span,
                is_placeholder: false,
                has_const_keyword: false,
            });
        }
        statements.push(b::stmt(
            b::try_expr(
                b::method(b::name(object, span), "set_graph", vec![trace], span),
                span,
            ),
            span,
        ));
        let transferable = Type::Class(class.to_owned()).is_thread_safe_in(&self.program.classes);
        if transferable {
            let data_type = b::ty_path(&data_name(class), vec![], span);
            let reference = Box::new(r::Ty {
                id: r::DUMMY_NODE_ID,
                kind: r::TyKind::Ref(None, data_type, r::Mutability::Not),
                span,
            });
            let mut checks = Vec::new();
            for field in self.program.classes[class].fields.keys() {
                let value = b::expr(
                    r::ExprKind::Field(
                        b::name("py_object_data", span),
                        Ident::new(Symbol::intern(&field_name(field)), span),
                    ),
                    span,
                );
                checks.push(b::stmt(
                    b::try_expr(
                        b::call(
                            "pyrustc_runtime::ensure_transferable",
                            vec![b::borrow(value, span)],
                            span,
                        ),
                        span,
                    ),
                    span,
                ));
            }
            let check = method_closure(
                "py_object_data",
                reference,
                self.result_type(&Type::None, span)?,
                b::block_expr(checks, Some(b::call("Ok", vec![b::unit(span)], span)), span),
                span,
            );
            statements.push(b::stmt(
                b::try_expr(
                    b::method(b::name(object, span), "set_transfer", vec![check], span),
                    span,
                ),
                span,
            ));
        }
        for (method_name_, setter, result_type) in [
            ("__repr__", "set_repr", Type::Str),
            ("__str__", "set_str", Type::Str),
            ("__bool__", "set_truth", Type::Bool),
            ("__len__", "set_truth", Type::Bool),
        ] {
            if method_name_ == "__len__"
                && self.program.classes[class].methods.contains_key("__bool__")
            {
                continue;
            }
            let Some(method) = self.program.classes[class].methods.get(method_name_) else {
                continue;
            };
            let types = vec![self.concrete_class_type(class, span)];
            let argument_type = Box::new(r::Ty {
                id: r::DUMMY_NODE_ID,
                kind: r::TyKind::Tup(types.into()),
                span,
            });
            let (capture, mut body) = self.weak_context(span)?;
            let invocation = self.invoke_class_method(
                method,
                class,
                tuple_field("py_protocol_arguments", 0, span),
                &[],
                &self.method_result_type(method),
                span,
            )?;
            let invocation = if method_name_ == "__len__" {
                b::try_expr(
                    b::call("pyrustc_runtime::truth_from_length", vec![invocation], span),
                    span,
                )
            } else {
                invocation
            };
            let invocation = b::call("Ok", vec![invocation], span);
            if transferable {
                if let Some(factory) = self.object_thread_factory(
                    &[method.clone()],
                    argument_type.clone(),
                    &result_type,
                    invocation.clone(),
                    span,
                )? {
                    let setter = match setter {
                        "set_repr" => "set_thread_repr_factory",
                        "set_str" => "set_thread_str_factory",
                        _ => "set_thread_truth_factory",
                    };
                    statements.push(b::stmt(
                        b::try_expr(
                            b::method(b::name(object, span), setter, vec![factory], span),
                            span,
                        ),
                        span,
                    ));
                }
            }
            let closure = method_closure(
                "py_protocol_arguments",
                argument_type,
                self.result_type(&result_type, span)?,
                b::block_expr(std::mem::take(&mut body), Some(invocation), span),
                span,
            );
            // The method invocation validates its defining class epoch. The
            // allocation caller's module may be an unrelated failed importer.
            let callback = b::method(
                b::call("pyrustc_runtime::Callable::new", vec![closure], span),
                "with_module_epoch",
                vec![b::name("None", span)],
                span,
            );
            let callback = b::block_expr(vec![capture], Some(callback), span);
            statements.push(b::stmt(
                b::try_expr(
                    b::method(b::name(object, span), setter, vec![callback], span),
                    span,
                ),
                span,
            ));
        }
        let (capture, mut body) = self.weak_context(span)?;
        let other = tuple_field("py_protocol_arguments", 1, span);
        let mut comparison = b::lit_bool(false, span);
        for right_class in self.program.classes.keys().rev() {
            let recovered = b::try_expr(
                object_value_method(
                    other.clone(),
                    "as_object",
                    b::ty_path(&data_name(right_class), vec![], span),
                    span,
                ),
                span,
            );
            let result = self.concrete_class_equality(
                class,
                tuple_field("py_protocol_arguments", 0, span),
                right_class,
                recovered,
                span,
            )?;
            comparison = conditional(
                object_value_method(
                    other.clone(),
                    "is_type",
                    b::ty_path(&data_name(right_class), vec![], span),
                    span,
                ),
                result,
                comparison,
                span,
            );
        }
        let argument_type = Box::new(r::Ty {
            id: r::DUMMY_NODE_ID,
            kind: r::TyKind::Tup(
                vec![
                    self.concrete_class_type(class, span),
                    b::ty_path("pyrustc_runtime::ObjectValue", vec![], span),
                ]
                .into(),
            ),
            span,
        });
        let closure = method_closure(
            "py_protocol_arguments",
            argument_type.clone(),
            self.result_type(&Type::Bool, span)?,
            b::block_expr(
                std::mem::take(&mut body),
                Some(b::call("Ok", vec![comparison.clone()], span)),
                span,
            ),
            span,
        );
        if transferable {
            let mut methods = BTreeMap::new();
            for right in self.program.classes.keys() {
                let left_method = self.program.classes[class].methods.get("__eq__");
                let right_method = self.program.classes[right].methods.get("__eq__");
                let priority = class != right
                    && self.program.classes[right]
                        .mro
                        .iter()
                        .any(|base| base == class);
                let selected = if priority && right_method.is_some() {
                    right_method.map(|method| (method, class))
                } else if left_method.is_some() {
                    left_method.map(|method| (method, right.as_str()))
                } else {
                    right_method.map(|method| (method, class))
                };
                if let Some((method, other)) = selected {
                    if self.class_accepts(
                        &method.signature.parameters[1].1,
                        &Type::Class(other.to_owned()),
                    ) {
                        methods.insert((method.owner.clone(), method.name.clone()), method.clone());
                    }
                }
            }
            if let Some(factory) = self.object_thread_factory(
                &methods.into_values().collect::<Vec<_>>(),
                argument_type,
                &Type::Bool,
                b::call("Ok", vec![comparison.clone()], span),
                span,
            )? {
                statements.push(b::stmt(
                    b::try_expr(
                        b::method(
                            b::name(object, span),
                            "set_thread_erased_eq_factory",
                            vec![factory],
                            span,
                        ),
                        span,
                    ),
                    span,
                ));
            }
        }
        let callback = b::block_expr(
            vec![capture],
            Some(b::method(
                b::call("pyrustc_runtime::Callable::new", vec![closure], span),
                "with_module_epoch",
                vec![b::name("None", span)],
                span,
            )),
            span,
        );
        statements.push(b::stmt(
            b::try_expr(
                b::method(b::name(object, span), "set_erased_eq", vec![callback], span),
                span,
            ),
            span,
        ));
        Ok(statements)
    }

    fn object_thread_factory(
        &self,
        methods: &[MethodInfo],
        arguments: Box<r::Ty>,
        result: &Type,
        invocation: Box<r::Expr>,
        span: Span,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let mut lowering = self.clone();
        let Some((captures, checks, child)) = lowering.thread_context_for_methods(methods, span)?
        else {
            return Ok(None);
        };
        let closure = method_closure(
            "py_protocol_arguments",
            arguments.clone(),
            self.result_type(result, span)?,
            b::block_expr(child, Some(invocation), span),
            span,
        );
        let callable_type = b::ty_path(
            "pyrustc_runtime::ThreadCallable",
            vec![arguments, self.native_type(result, span)?],
            span,
        );
        let return_type = b::ty_path("pyrustc_runtime::PyResult", vec![callable_type], span);
        let callable = b::method(
            b::call("pyrustc_runtime::ThreadCallable::new", vec![closure], span),
            "with_module_epoch",
            vec![b::name("None", span)],
            span,
        );
        let body = b::block_expr(checks, Some(b::call("Ok", vec![callable], span)), span);
        let factory = method_closure(
            "py_protocol_factory_arguments",
            self.native_type(&Type::None, span)?,
            return_type,
            body,
            span,
        );
        Ok(Some(b::block_expr(
            captures,
            Some(b::method(
                b::call("pyrustc_runtime::Callable::new", vec![factory], span),
                "with_module_epoch",
                vec![b::name("None", span)],
                span,
            )),
            span,
        )))
    }

    pub(super) fn class_identity(
        &self,
        left: Box<r::Expr>,
        right: Box<r::Expr>,
        left_type: &Type,
        right_type: &Type,
        span: Span,
    ) -> Result<Option<Box<r::Expr>>, String> {
        if matches!(
            (left_type, right_type),
            (Type::ClassObject(_), Type::ClassObject(_))
        ) {
            return Ok(Some(b::try_expr(
                b::call(
                    "pyrustc_runtime::PyIdentity::py_is",
                    vec![b::borrow(left, span), b::borrow(right, span)],
                    span,
                ),
                span,
            )));
        }
        let (Type::Class(left_class), Type::Class(right_class)) = (left_type, right_type) else {
            return Ok(None);
        };
        let result = self.class_pair_dispatch(
            left,
            right,
            left_class,
            right_class,
            span,
            &mut |left_class, left, right_class, right| {
                Ok(if left_class == right_class {
                    b::method(left, "is", vec![b::borrow(right, span)], span)
                } else {
                    b::block_expr(
                        vec![
                            b::stmt(b::call("drop", vec![left], span), span),
                            b::stmt(b::call("drop", vec![right], span), span),
                        ],
                        Some(b::lit_bool(false, span)),
                        span,
                    )
                })
            },
        )?;
        Ok(Some(result))
    }

    pub(super) fn class_equality(
        &self,
        left: Box<r::Expr>,
        right: Box<r::Expr>,
        left_type: &Type,
        right_type: &Type,
        span: Span,
    ) -> Result<Option<Box<r::Expr>>, String> {
        if matches!(
            (left_type, right_type),
            (Type::ClassObject(_), Type::ClassObject(_))
        ) {
            return Ok(Some(b::try_expr(
                b::call(
                    "pyrustc_runtime::equal",
                    vec![b::borrow(left, span), b::borrow(right, span)],
                    span,
                ),
                span,
            )));
        }
        let (Type::Class(left_class), Type::Class(right_class)) = (left_type, right_type) else {
            return Ok(None);
        };
        let result = self.class_pair_dispatch(
            left,
            right,
            left_class,
            right_class,
            span,
            &mut |left_class, left, right_class, right| {
                self.concrete_class_equality(left_class, left, right_class, right, span)
            },
        )?;
        Ok(Some(result))
    }

    fn concrete_class_equality(
        &self,
        left_class: &str,
        left: Box<r::Expr>,
        right_class: &str,
        right: Box<r::Expr>,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let left_method = self.program.classes[left_class].methods.get("__eq__");
        let right_method = self.program.classes[right_class].methods.get("__eq__");
        let right_has_priority = left_class != right_class
            && self.program.classes[right_class]
                .mro
                .iter()
                .any(|ancestor| ancestor == left_class);
        let selected = if right_has_priority && right_method.is_some() {
            right_method
                .map(|method| (method, right_class, right.clone(), left_class, left.clone()))
        } else if left_method.is_some() {
            left_method.map(|method| (method, left_class, left.clone(), right_class, right.clone()))
        } else {
            right_method
                .map(|method| (method, right_class, right.clone(), left_class, left.clone()))
        };
        if let Some((method, receiver_class, receiver, argument_class, argument)) = selected {
            let argument_type = &method.signature.parameters[1].1;
            if self.class_accepts(argument_type, &Type::Class(argument_class.to_owned())) {
                let receiver =
                    self.inject_concrete_class(receiver, receiver_class, &method.owner, span)?;
                let argument =
                    self.inject_concrete_class(argument, argument_class, argument_class, span)?;
                let argument = self.coerce(
                    argument,
                    &Type::Class(argument_class.to_owned()),
                    argument_type,
                    span,
                )?;
                return Ok(b::block_expr(
                    self.method_epoch_guard(method, span)?,
                    Some(b::try_expr(
                        b::call(
                            &method_name(&method.owner, &method.name),
                            vec![receiver, argument, b::borrow(b::name("py_ctx", span), span)],
                            span,
                        ),
                        span,
                    )),
                    span,
                ));
            }
        }
        Ok(if left_class == right_class {
            b::method(left, "is", vec![b::borrow(right, span)], span)
        } else {
            b::block_expr(
                vec![
                    b::stmt(b::call("drop", vec![left], span), span),
                    b::stmt(b::call("drop", vec![right], span), span),
                ],
                Some(b::lit_bool(false, span)),
                span,
            )
        })
    }

    fn class_pair_dispatch(
        &self,
        left: Box<r::Expr>,
        right: Box<r::Expr>,
        left_class: &str,
        right_class: &str,
        span: Span,
        branch: &mut impl FnMut(&str, Box<r::Expr>, &str, Box<r::Expr>) -> Result<Box<r::Expr>, String>,
    ) -> Result<Box<r::Expr>, String> {
        let right_name = "py_object_comparison_right";
        let left_name = "py_object_comparison_left";
        let result = self.map_class_cases(
            b::name(left_name, span),
            &self.class_cases(left_class),
            span,
            &mut |actual_left, left| {
                let concrete = "py_object_comparison_concrete";
                let right = self.map_class_cases(
                    b::name(right_name, span),
                    &self.class_cases(right_class),
                    span,
                    &mut |actual_right, right| {
                        branch(
                            actual_left,
                            b::method(b::name(concrete, span), "clone", vec![], span),
                            actual_right,
                            right,
                        )
                    },
                )?;
                Ok(b::block_expr(
                    vec![b::binding(concrete, None, Some(left), span)],
                    Some(right),
                    span,
                ))
            },
        )?;
        Ok(b::block_expr(
            vec![
                b::binding(left_name, None, Some(left), span),
                b::binding(right_name, None, Some(right), span),
            ],
            Some(result),
            span,
        ))
    }

    pub(super) fn with_statement(
        &mut self,
        statement: &p::Stmt,
    ) -> Result<Option<Vec<r::Stmt>>, String> {
        let (items, body, asynchronous) = match statement {
            p::Stmt::With(node) => (&node.items, &node.body, false),
            p::Stmt::AsyncWith(node) => (&node.items, &node.body, true),
            _ => return Ok(None),
        };
        let span = self.span(statement);
        let first = items
            .first()
            .ok_or_else(|| self.error(statement, "with requires a context manager"))?;
        let Type::Class(class_name) = self.kind(&first.context_expr)? else {
            return Err(self.error(
                &first.context_expr,
                "a native context manager must have a declared class type",
            ));
        };
        let enter_name = if asynchronous {
            "__aenter__"
        } else {
            "__enter__"
        };
        let exit_name = if asynchronous {
            "__aexit__"
        } else {
            "__exit__"
        };
        let class = self.program.classes[&class_name].clone();
        let enter_method = class.methods.get(enter_name).cloned().ok_or_else(|| {
            self.error(&first.context_expr, "context manager has no entry method")
        })?;
        let exit_method =
            class.methods.get(exit_name).cloned().ok_or_else(|| {
                self.error(&first.context_expr, "context manager has no exit method")
            })?;
        if exit_method.signature.parameters.len() != 4 {
            return Err(self.error(statement, "context manager exit method requires exception type, value, and traceback parameters"));
        }
        let entry_type = if asynchronous {
            enter_method.signature.return_type.clone()
        } else {
            self.method_result_type(&enter_method)
        };
        let exit_type = if asynchronous {
            exit_method.signature.return_type.clone()
        } else {
            self.method_result_type(&exit_method)
        };
        let manager_name = self.temporary();
        let entry_name = self.temporary();
        let outcome_name = self.temporary();
        let error_name = self.temporary();
        let suppressed_name = self.temporary();
        let exit_outcome_name = self.temporary();
        let manager = self.expression(&first.context_expr)?;
        let mut statements = self.traced_binding(
            &manager_name,
            Some(self.native_type(&Type::Class(class_name.clone()), span)?),
            manager,
            &Type::Class(class_name.clone()),
            span,
        )?;
        let mut entered = self.map_class_cases(
            b::method(b::name(&manager_name, span), "clone", vec![], span),
            &self.class_cases(&class_name),
            span,
            &mut |actual, receiver| {
                let method = &self.program.classes[actual].methods[enter_name];
                self.invoke_class_method(
                    method,
                    actual,
                    receiver,
                    &[],
                    &self.method_result_type(&enter_method),
                    span,
                )
            },
        )?;
        if asynchronous {
            entered = self.awaited_native_value(entered, span);
        }
        statements.extend(self.traced_binding(
            &entry_name,
            Some(self.native_type(&entry_type, span)?),
            entered,
            &entry_type,
            span,
        )?);
        let mut prefix = Vec::new();
        if let Some(target) = &first.optional_vars {
            prefix.extend(self.with_target_store(
                target,
                b::name(&entry_name, span),
                &entry_type,
                span,
            )?);
        } else {
            prefix.push(b::stmt(
                b::call("drop", vec![b::name(&entry_name, span)], span),
                span,
            ));
        }
        if self.capture_graph.is_some() && entry_type.graph_bearing() {
            let cell = format!("py_graph_{entry_name}");
            prefix.push(b::stmt(
                b::try_expr(b::method(b::name(&cell, span), "clear", vec![], span), span),
                span,
            ));
            prefix.push(b::stmt(
                b::call("drop", vec![b::name(&cell, span)], span),
                span,
            ));
        }
        let nested_body = if items.len() > 1 {
            let mut nested = statement.clone();
            match &mut nested {
                p::Stmt::With(node) => node.items = items[1..].to_vec(),
                p::Stmt::AsyncWith(node) => node.items = items[1..].to_vec(),
                _ => unreachable!(),
            }
            vec![nested]
        } else {
            body.clone()
        };
        let captured = self.capture_flow(&nested_body, prefix, None, span)?;
        statements.extend(self.traced_binding(
            &outcome_name,
            Some(self.flow_result_type(span)?),
            captured,
            &Type::Error,
            span,
        )?);
        let error = b::method(
            b::method(
                b::method(b::name(&outcome_name, span), "as_ref", vec![], span),
                "err",
                vec![],
                span,
            ),
            "cloned",
            vec![],
            span,
        );
        statements.push(b::binding(
            &error_name,
            Some(b::ty_path(
                "Option",
                vec![b::ty_path("pyrustc_runtime::PyError", vec![], span)],
                span,
            )),
            Some(error),
            span,
        ));
        statements.push(b::binding(
            &suppressed_name,
            Some(b::ty_path("bool", vec![], span)),
            Some(b::lit_bool(false, span)),
            span,
        ));

        let mut arguments = Vec::new();
        for (index, (_, ty)) in exit_method.signature.parameters.iter().skip(1).enumerate() {
            let value = self.with_exit_argument(&error_name, index, ty, span)?;
            let name = self.temporary();
            statements.push(b::binding(
                &name,
                Some(self.native_type(ty, span)?),
                Some(value),
                span,
            ));
            arguments.push(ClassArgument {
                keyword: None,
                dynamic: false,
                name,
                ty: ty.clone(),
            });
        }
        let mut exited = self.map_class_cases(
            b::method(b::name(&manager_name, span), "clone", vec![], span),
            &self.class_cases(&class_name),
            span,
            &mut |actual, receiver| {
                let method = &self.program.classes[actual].methods[exit_name];
                self.invoke_class_method(
                    method,
                    actual,
                    receiver,
                    &arguments,
                    &self.method_result_type(&exit_method),
                    span,
                )
            },
        )?;
        if asynchronous {
            exited = self.awaited_native_value(exited, span);
        }
        let exit_value_name = self.temporary();
        let truth = b::try_expr(
            b::call(
                "pyrustc_runtime::truthy",
                vec![b::borrow(b::name(&exit_value_name, span), span)],
                span,
            ),
            span,
        );
        let suppress = b::stmt(
            b::assign(b::name(&suppressed_name, span), truth, span),
            span,
        );
        let exit_body = vec![
            b::binding(
                &exit_value_name,
                Some(self.native_type(&exit_type, span)?),
                Some(exited),
                span,
            ),
            b::stmt(
                b::expr(
                    r::ExprKind::If(
                        b::method(b::name(&error_name, span), "is_some", vec![], span),
                        b::block(vec![suppress], span),
                        None,
                    ),
                    span,
                ),
                span,
            ),
        ];
        let active = b::method(
            b::method(b::name(&error_name, span), "clone", vec![], span),
            "or",
            vec![b::call("pyrustc_runtime::active_exception", vec![], span)],
            span,
        );
        let exit_captured = self.capture_native_flow(exit_body, Some(active), span)?;
        statements.push(b::binding(
            &exit_outcome_name,
            Some(self.flow_result_type(span)?),
            Some(exit_captured),
            span,
        ));
        let failed = b::stmt(
            b::assign(
                b::name(&outcome_name, span),
                b::name(&exit_outcome_name, span),
                span,
            ),
            span,
        );
        let suppressed = b::stmt(
            b::assign(
                b::name(&outcome_name, span),
                b::call(
                    "Ok",
                    vec![b::name("pyrustc_runtime::Flow::Next", span)],
                    span,
                ),
                span,
            ),
            span,
        );
        let success = b::expr(
            r::ExprKind::If(
                b::name(&suppressed_name, span),
                b::block(vec![suppressed], span),
                None,
            ),
            span,
        );
        statements.push(b::stmt(
            b::expr(
                r::ExprKind::If(
                    b::method(b::name(&exit_outcome_name, span), "is_err", vec![], span),
                    b::block(vec![failed], span),
                    Some(success),
                ),
                span,
            ),
            span,
        ));
        statements.push(b::stmt(self.dispatch_flow(&outcome_name, span), span));
        Ok(Some(vec![b::stmt(
            b::block_expr(statements, Some(b::unit(span)), span),
            span,
        )]))
    }

    fn with_exit_argument(
        &self,
        error: &str,
        index: usize,
        target: &Type,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let present_type = match target {
            Type::Union(items) => items
                .iter()
                .find(|ty| **ty != Type::None)
                .cloned()
                .ok_or("exit argument requires an exception-related optional type")?,
            other => other.clone(),
        };
        let error_value = b::method(b::name(error, span), "as_ref", vec![], span);
        let error_value = b::method(error_value, "unwrap", vec![], span);
        let present = match index {
            0 => b::call(
                "pyrustc_runtime::ExceptionType::from_error",
                vec![error_value],
                span,
            ),
            1 => b::method(error_value, "clone", vec![], span),
            2 => b::call(
                "pyrustc_runtime::Traceback::from_error",
                vec![error_value],
                span,
            ),
            _ => return Err("invalid context manager exit argument".to_owned()),
        };
        let present = self.coerce(present, &present_type, target, span)?;
        let absent = self.coerce(b::unit(span), &Type::None, target, span)?;
        Ok(conditional(
            b::method(b::name(error, span), "is_some", vec![], span),
            present,
            absent,
            span,
        ))
    }

    fn with_target_store(
        &mut self,
        target: &p::Expr,
        value: Box<r::Expr>,
        source: &Type,
        span: Span,
    ) -> Result<Vec<r::Stmt>, String> {
        if let p::Expr::Tuple(tuple) = target {
            let Type::Tuple(items) = source else {
                return Err(self.error(target, "with target unpacking requires a fixed tuple"));
            };
            if tuple.elts.len() != items.len() {
                return Err(self.error(target, "with target unpacking has an inconsistent length"));
            }
            let name = self.temporary();
            let mut output = vec![b::binding(&name, None, Some(value), span)];
            for (index, (target, ty)) in tuple.elts.iter().zip(items).enumerate() {
                output.extend(self.with_target_store(
                    target,
                    tuple_field(&name, index, span),
                    ty,
                    span,
                )?);
            }
            return Ok(output);
        }
        let value = self.coerce(value, source, &self.target_type(target)?, span)?;
        Ok(vec![b::stmt(self.store(target, value)?, span)])
    }
}

fn data_name(class: &str) -> String {
    format!("py_data_{class}")
}

fn own_class_methods(class: &ClassInfo) -> Vec<&MethodInfo> {
    let mut methods = class.own_methods.values().collect::<Vec<_>>();
    for property in class.own_properties.values() {
        methods.push(&property.getter);
        if let Some(setter) = &property.setter {
            methods.push(setter);
        }
    }
    methods
}

fn evaluated_class_arguments(arguments: &[ClassArgument]) -> super::calls::EvaluatedCall {
    let mut evaluated = super::calls::EvaluatedCall {
        dynamic_pack: None,
        statements: vec![],
        positional: vec![],
        keywords: BTreeMap::new(),
        keyword_order: vec![],
    };
    for argument in arguments {
        let value = super::calls::EvaluatedArgument {
            name: argument.name.clone(),
            ty: argument.ty.clone(),
        };
        if argument.dynamic {
            evaluated.dynamic_pack = Some(value);
        } else if let Some(keyword) = &argument.keyword {
            evaluated.keyword_order.push(keyword.clone());
            evaluated.keywords.insert(keyword.clone(), value);
        } else {
            evaluated.positional.push(value);
        }
    }
    evaluated
}

fn field_name(field: &str) -> String {
    format!("py_field_{field}")
}
fn method_name(class: &str, method: &str) -> String {
    format!("py_method_{class}_{method}")
}

fn object_field(receiver: Box<r::Expr>, name: &str, span: Span) -> Box<r::Expr> {
    b::expr(
        r::ExprKind::Field(
            b::method(receiver, "data", vec![], span),
            Ident::new(Symbol::intern(&field_name(name)), span),
        ),
        span,
    )
}

fn tuple_field(name: &str, index: usize, span: Span) -> Box<r::Expr> {
    let value = b::expr(
        r::ExprKind::Field(
            b::name(name, span),
            Ident::new(Symbol::intern(&index.to_string()), span),
        ),
        span,
    );
    b::method(value, "clone", vec![], span)
}

fn local_name(lowering: &Lowering<'_>, name: &str, span: Span) -> Box<r::Expr> {
    let value = b::name(&format!("py_v_{name}"), span);
    if lowering.cells.contains(name) {
        b::try_expr(b::method(value, "get", vec![], span), span)
    } else if lowering.protected_locals.contains(name) {
        b::try_expr(
            b::call(
                "pyrustc_runtime::read_local",
                vec![b::borrow(value, span), b::lit_str(name, span)],
                span,
            ),
            span,
        )
    } else {
        b::method(value, "clone", vec![], span)
    }
}

fn conditional(
    condition: Box<r::Expr>,
    positive: Box<r::Expr>,
    negative: Box<r::Expr>,
    span: Span,
) -> Box<r::Expr> {
    let positive = b::block(
        vec![r::Stmt {
            id: r::DUMMY_NODE_ID,
            kind: r::StmtKind::Expr(positive),
            span,
        }],
        span,
    );
    b::expr(
        r::ExprKind::If(
            condition,
            positive,
            Some(b::block_expr(vec![], Some(negative), span)),
        ),
        span,
    )
}

fn attribute_name_test(name: &str, field: &str, span: Span) -> Box<r::Expr> {
    b::binary(
        r::BinOpKind::Eq,
        b::method(b::name(name, span), "as_str", vec![], span),
        b::lit_str(field, span),
        span,
    )
}

fn tuple_type(
    lowering: &Lowering<'_>,
    parameters: &[Type],
    span: Span,
) -> Result<Box<r::Ty>, String> {
    Ok(Box::new(r::Ty {
        id: r::DUMMY_NODE_ID,
        kind: r::TyKind::Tup(
            parameters
                .iter()
                .map(|ty| lowering.native_type(ty, span))
                .collect::<Result<Vec<_>, _>>()?
                .into(),
        ),
        span,
    }))
}

fn method_closure(
    argument: &str,
    argument_type: Box<r::Ty>,
    return_type: Box<r::Ty>,
    body: Box<r::Expr>,
    span: Span,
) -> Box<r::Expr> {
    let parameter = r::Param {
        attrs: Default::default(),
        ty: argument_type,
        pat: b::pattern(argument, false, span),
        id: r::DUMMY_NODE_ID,
        span,
        is_placeholder: false,
        has_const_keyword: false,
    };
    b::expr(
        r::ExprKind::Closure(Box::new(r::Closure {
            binder: r::ClosureBinder::NotPresent,
            capture_clause: r::CaptureBy::Value { move_kw: span },
            constness: r::Const::No,
            coroutine_marker: None,
            movability: r::Movability::Movable,
            fn_decl: Box::new(r::FnDecl {
                inputs: vec![parameter].into(),
                output: r::FnRetTy::Ty(return_type),
            }),
            body,
            fn_decl_span: span,
            fn_arg_span: span,
        })),
        span,
    )
}

fn object_value_method(
    receiver: Box<r::Expr>,
    name: &str,
    argument: Box<r::Ty>,
    span: Span,
) -> Box<r::Expr> {
    let mut method = b::method(receiver, name, vec![], span);
    let r::ExprKind::MethodCall(call) = &mut method.kind else {
        unreachable!()
    };
    call.seg.args = Some(Box::new(r::GenericArgs::AngleBracketed(
        r::AngleBracketedArgs {
            span,
            args: vec![r::AngleBracketedArg::Arg(r::GenericArg::Type(argument))].into(),
        },
    )));
    method
}
