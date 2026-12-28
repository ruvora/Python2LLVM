//! Native annotation scopes for PEP 695 declarations; no runtime source eval.
use super::*;
pub(super) const CLASS_FACTORY: &str = "\0pyrust-generic-class";
pub(super) const BOUND: &str = "\0pyrust-type-bound";
const FUNCTION_FACTORY: &str = "\0pyrust-generic-function";
const ASYNC_FACTORY: &str = "\0pyrust-generic-async-function";
const ALIAS_FACTORY: &str = "\0pyrust-generic-alias";
const ALIAS_VALUE: &str = "\0pyrust-alias-value";
pub(super) fn is_factory(node: &p::StmtFunctionDef) -> bool {
    matches!(
        node.type_comment.as_deref(),
        Some(CLASS_FACTORY) | Some(FUNCTION_FACTORY) | Some(ASYNC_FACTORY) | Some(ALIAS_FACTORY)
    )
}
pub(super) fn is_bound(node: &p::StmtFunctionDef) -> bool {
    matches!(
        node.type_comment.as_deref(),
        Some(BOUND) | Some(ALIAS_VALUE)
    )
}
pub(super) fn alias_owner(node: &p::StmtFunctionDef) -> Option<&p::StmtTypeAlias> {
    (node.type_comment.as_deref() == Some(ALIAS_FACTORY))
        .then(|| {
            node.body.iter().find_map(|stmt| {
                if let p::Stmt::TypeAlias(node) = stmt {
                    Some(node)
                } else {
                    None
                }
            })
        })
        .flatten()
}
pub(super) fn alias_name(node: &p::StmtTypeAlias) -> &str {
    let p::Expr::Name(name) = &*node.name else {
        unreachable!("validated type alias name")
    };
    name.id.as_str()
}
pub(super) fn is_type_params_binding(statement: &p::Stmt) -> bool {
    matches!(statement,p::Stmt::Assign(n)if matches!(&*n.value,p::Expr::Name(n)if n.id.as_str()==".type_params"))
}
pub(super) fn owner(node: &p::StmtFunctionDef) -> Option<&p::StmtClassDef> {
    (node.type_comment.as_deref() == Some(CLASS_FACTORY))
        .then(|| {
            node.body.iter().find_map(|s| {
                if let p::Stmt::ClassDef(c) = s {
                    Some(c)
                } else {
                    None
                }
            })
        })
        .flatten()
}
pub(super) fn function_owner(node: &p::StmtFunctionDef) -> Option<&p::StmtFunctionDef> {
    matches!(
        node.type_comment.as_deref(),
        Some(FUNCTION_FACTORY) | Some(ASYNC_FACTORY)
    )
    .then(|| {
        node.body.iter().find_map(|stmt| match stmt {
            p::Stmt::FunctionDef(n) if !is_bound(n) => Some(n),
            _ => None,
        })
    })
    .flatten()
}
pub(super) fn parameter(param: &p::TypeParam) -> (&str, &'static str, Option<&p::Expr>) {
    match param {
        p::TypeParam::TypeVar(n) => (n.name.as_str(), "TypeVar", n.bound.as_deref()),
        p::TypeParam::ParamSpec(n) => (n.name.as_str(), "ParamSpec", None),
        p::TypeParam::TypeVarTuple(n) => (n.name.as_str(), "TypeVarTuple", None),
    }
}
fn name(name: &str, range: p::text_size::TextRange, ctx: p::ExprContext) -> p::Expr {
    p::Expr::Name(p::ExprName {
        range,
        id: name.into(),
        ctx,
    })
}
fn assign(key: &str, value: p::Expr, range: p::text_size::TextRange) -> p::Stmt {
    p::Stmt::Assign(p::StmtAssign {
        range,
        targets: vec![name(key, range, p::ExprContext::Store)],
        value: Box::new(value),
        type_comment: None,
    })
}
fn empty_args() -> Box<p::Arguments> {
    Box::new(p::Arguments {
        range: Default::default(),
        posonlyargs: vec![],
        args: vec![],
        vararg: None,
        kwonlyargs: vec![],
        kwarg: None,
    })
}
pub(super) fn bound_function(param: &p::TypeParam) -> Option<p::StmtFunctionDef> {
    let (key, _, bound) = parameter(param);
    let bound = bound?;
    let range = param.range();
    let mut args = empty_args();
    args.posonlyargs.push(p::ArgWithDefault {
        range,
        def: p::Arg {
            range,
            arg: ".format".into(),
            annotation: None,
            type_comment: None,
        },
        default: Some(Box::new(p::Expr::Constant(p::ExprConstant {
            range,
            value: p::Constant::Int(1.into()),
            kind: None,
        }))),
    });
    Some(p::StmtFunctionDef {
        range,
        name: key.into(),
        args,
        body: vec![p::Stmt::Return(p::StmtReturn {
            range,
            value: Some(Box::new(bound.clone())),
        })],
        decorator_list: vec![],
        returns: None,
        type_comment: Some(BOUND.into()),
        type_params: vec![],
    })
}
pub(super) fn alias_evaluator(node: &p::StmtTypeAlias) -> p::StmtFunctionDef {
    let param = p::TypeParam::TypeVar(p::TypeParamTypeVar {
        range: node.range,
        name: alias_name(node).into(),
        bound: Some(node.value.clone()),
    });
    let mut function = bound_function(&param).unwrap();
    function.type_comment = Some(ALIAS_VALUE.into());
    function
}
pub(super) fn alias_factory(node: &p::StmtTypeAlias) -> p::StmtFunctionDef {
    let range = node.range;
    let mut body = Vec::new();
    for param in &node.type_params {
        if let Some(bound) = bound_function(param) {
            body.push(p::Stmt::FunctionDef(bound));
        }
        body.push(assign(
            parameter(param).0,
            p::Expr::Constant(p::ExprConstant {
                range: param.range(),
                value: p::Constant::None,
                kind: None,
            }),
            param.range(),
        ));
    }
    let mut inner = node.clone();
    inner.type_params.clear();
    body.push(p::Stmt::TypeAlias(inner));
    p::StmtFunctionDef {
        range,
        name: format!("<generic parameters of {}>", alias_name(node)).into(),
        args: empty_args(),
        body,
        decorator_list: vec![],
        returns: None,
        type_comment: Some(ALIAS_FACTORY.into()),
        type_params: node.type_params.clone(),
    }
}
/// This synthetic AST is used for lexical analysis and native code metadata.
/// Its placeholder assignments never execute; generic_parameter_body lowers the
/// exact allocation and return path without introducing a class-name local.
pub(super) fn class_factory(node: &p::StmtClassDef) -> p::StmtFunctionDef {
    let range = p::text_size::TextRange::new(
        node.decorator_list
            .first()
            .map_or(node.start(), Ranged::start),
        node.end(),
    );
    let mut body = Vec::new();
    for param in &node.type_params {
        if let Some(bound) = bound_function(param) {
            body.push(p::Stmt::FunctionDef(bound));
        }
        body.push(assign(
            parameter(param).0,
            p::Expr::Constant(p::ExprConstant {
                range: param.range(),
                value: p::Constant::None,
                kind: None,
            }),
            param.range(),
        ));
    }
    body.push(assign(
        ".type_params",
        p::Expr::Tuple(p::ExprTuple {
            range,
            elts: node
                .type_params
                .iter()
                .map(|p| name(parameter(p).0, p.range(), p::ExprContext::Load))
                .collect(),
            ctx: p::ExprContext::Load,
        }),
        range,
    ));
    body.push(assign(
        ".generic_base",
        p::Expr::Constant(p::ExprConstant {
            range,
            value: p::Constant::None,
            kind: None,
        }),
        range,
    ));
    let mut inner = node.clone();
    inner.range = range;
    inner.type_params.clear();
    inner.decorator_list.clear();
    inner
        .bases
        .push(name(".generic_base", range, p::ExprContext::Load));
    let insertion = usize::from(
        matches!(inner.body.first(),Some(p::Stmt::Expr(n))if matches!(&*n.value,p::Expr::Constant(n)if matches!(n.value,p::Constant::Str(_)))),
    );
    inner.body.insert(
        insertion,
        assign(
            "__type_params__",
            name(".type_params", range, p::ExprContext::Load),
            range,
        ),
    );
    body.push(p::Stmt::ClassDef(inner));
    p::StmtFunctionDef {
        range,
        name: format!("<generic parameters of {}>", node.name).into(),
        args: empty_args(),
        body,
        decorator_list: vec![],
        returns: None,
        type_comment: Some(CLASS_FACTORY.into()),
        type_params: node.type_params.clone(),
    }
}
pub(super) fn function_factory(
    node: &p::StmtFunctionDef,
    class_name: Option<&str>,
    kind: &str,
) -> p::StmtFunctionDef {
    let range = p::text_size::TextRange::new(
        node.decorator_list
            .first()
            .map_or(node.start(), Ranged::start),
        node.end(),
    );
    let mut inner = node.clone();
    inner.range = range;
    inner.type_params.clear();
    inner.decorator_list.clear();
    let mut args = empty_args();
    let mut default_index = 0i64;
    let mut keyword_defaults = false;
    for arg in inner
        .args
        .posonlyargs
        .iter_mut()
        .chain(&mut inner.args.args)
    {
        if let Some(default) = &mut arg.default {
            let expr = p::Expr::Subscript(p::ExprSubscript {
                range: default.range(),
                value: Box::new(name(".defaults", range, p::ExprContext::Load)),
                slice: Box::new(p::Expr::Constant(p::ExprConstant {
                    range,
                    value: p::Constant::Int(default_index.into()),
                    kind: None,
                })),
                ctx: p::ExprContext::Load,
            });
            *default = Box::new(expr);
            default_index += 1;
        }
    }
    let private = Scope {
        class_name: class_name.map(str::to_owned),
        ..Default::default()
    };
    for arg in &mut inner.args.kwonlyargs {
        if let Some(default) = &mut arg.default {
            keyword_defaults = true;
            *default = Box::new(p::Expr::Subscript(p::ExprSubscript {
                range: default.range(),
                value: Box::new(name(".kwdefaults", range, p::ExprContext::Load)),
                slice: Box::new(p::Expr::Constant(p::ExprConstant {
                    range,
                    value: p::Constant::Str(private.mangle(arg.def.arg.as_str())),
                    kind: None,
                })),
                ctx: p::ExprContext::Load,
            }));
        }
    }
    for key in [
        if default_index > 0 {
            Some(".defaults")
        } else {
            None
        },
        if keyword_defaults {
            Some(".kwdefaults")
        } else {
            None
        },
    ]
    .into_iter()
    .flatten()
    {
        args.posonlyargs.push(p::ArgWithDefault {
            range,
            def: p::Arg {
                range,
                arg: key.into(),
                annotation: None,
                type_comment: None,
            },
            default: None,
        });
    }
    let mut body = Vec::new();
    for param in &node.type_params {
        if let Some(bound) = bound_function(param) {
            body.push(p::Stmt::FunctionDef(bound));
        }
        body.push(assign(
            parameter(param).0,
            p::Expr::Constant(p::ExprConstant {
                range: param.range(),
                value: p::Constant::None,
                kind: None,
            }),
            param.range(),
        ));
    }
    body.push(p::Stmt::FunctionDef(inner));
    p::StmtFunctionDef {
        range,
        name: format!("<generic parameters of {}>", node.name).into(),
        args,
        body,
        decorator_list: vec![],
        returns: None,
        type_comment: Some(
            if kind == "async" {
                ASYNC_FACTORY
            } else {
                FUNCTION_FACTORY
            }
            .into(),
        ),
        type_params: node.type_params.clone(),
    }
}
impl CompatProgram {
    pub(super) fn validate_type_alias(&self, node: &p::StmtTypeAlias) -> Result<(), String> {
        if !matches!(&*node.name, p::Expr::Name(_)) {
            return Err(self.diagnostic(node, "type alias target must be a name"));
        }
        let mut names = BTreeSet::new();
        for param in &node.type_params {
            let (name, _, bound) = parameter(param);
            if !names.insert(name) {
                return Err(self.diagnostic(param, "duplicate type parameter"));
            }
            if let Some(bound) = bound {
                self.validate_annotation_syntax(bound)?;
                self.validate_expr(bound)?;
            }
        }
        self.validate_annotation_syntax(&node.value)?;
        self.validate_expr(&node.value)
    }
    pub(super) fn validate_type_parameters(&self, node: &p::StmtClassDef) -> Result<(), String> {
        let mut names = BTreeSet::new();
        let private = Scope {
            class_name: Some(node.name.to_string()),
            ..Default::default()
        };
        for param in &node.type_params {
            let (key, _, bound) = parameter(param);
            if !names.insert(private.mangle(key)) {
                return Err(self.diagnostic(
                    param,
                    "duplicate type parameter after class private-name mangling",
                ));
            }
            if let Some(bound) = bound {
                self.validate_annotation_syntax(bound)?;
                self.validate_expr(bound)?;
            }
        }
        Ok(())
    }
    pub(super) fn validate_function_type_parameters(
        &self,
        node: &p::StmtFunctionDef,
    ) -> Result<(), String> {
        let mut names = BTreeSet::new();
        for param in &node.type_params {
            let (key, _, bound) = parameter(param);
            if !names.insert(key) {
                return Err(self.diagnostic(param, "duplicate type parameter"));
            }
            if let Some(bound) = bound {
                self.validate_annotation_syntax(bound)?;
                self.validate_expr(bound)?;
            }
        }
        Ok(())
    }
}
impl Generator {
    pub(super) fn type_alias_items(
        &mut self,
        node: &p::StmtTypeAlias,
        parent: &Scope,
        items: &mut Vec<Box<r::Item>>,
    ) -> Result<(), String> {
        if !node.type_params.is_empty() {
            let factory = alias_factory(node);
            let scope = self.function_scope(&factory, parent);
            items.push(self.function_with_kind(&factory, parent, "generic_alias")?);
            for param in &node.type_params {
                if let Some(bound) = bound_function(param) {
                    items.push(self.function_with_kind(&bound, &scope, "type_bound")?);
                    let child = self.function_scope(&bound, &scope);
                    self.definition_items(&bound.body, &child, items)?;
                }
            }
            self.definition_items(
                &[p::Stmt::TypeAlias(alias_owner(&factory).unwrap().clone())],
                &scope,
                items,
            )
        } else {
            let evaluator = alias_evaluator(node);
            items.push(self.function_with_kind(&evaluator, parent, "type_alias_value")?);
            let child = self.function_scope(&evaluator, parent);
            self.definition_items(&evaluator.body, &child, items)
        }
    }
    fn type_alias_value(
        &mut self,
        node: &p::StmtTypeAlias,
        scope: &Scope,
        parameters: Box<r::Expr>,
        statements: &mut Vec<r::Stmt>,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let evaluator = self.function_value_with_kind(
            &alias_evaluator(node),
            scope,
            "type_alias_value",
            statements,
            span,
        )?;
        let evaluator = b::method(
            b::method(evaluator, "object", vec![], span),
            "expect",
            vec![b::lit_str("native alias evaluator", span)],
            span,
        );
        let parameters = b::method(
            b::method(parameters, "object", vec![], span),
            "expect",
            vec![b::lit_str("alias parameter tuple", span)],
            span,
        );
        let returned = self.temporary();
        statements.push(b::binding(
            &returned,
            None,
            Some(b::try_expr(
                b::method(
                    b::name("heap", span),
                    "new_type_alias",
                    vec![b::lit_str(alias_name(node), span), parameters, evaluator],
                    span,
                ),
                span,
            )),
            span,
        ));
        Ok(b::try_expr(
            b::method(b::name(&returned, span), "get", vec![], span),
            span,
        ))
    }
    pub(super) fn type_alias_definition(
        &mut self,
        node: &p::StmtTypeAlias,
        parent: &Scope,
    ) -> Result<Vec<r::Stmt>, String> {
        let span = self.span(node);
        let mut statements = Vec::new();
        let value = if node.type_params.is_empty() {
            let empty = object(
                b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "tuple",
                        vec![vector(vec![], span)],
                        span,
                    ),
                    span,
                ),
                span,
            );
            let params = self.rooted(empty, &mut statements, span);
            self.type_alias_value(node, parent, b::name(&params, span), &mut statements, span)?
        } else {
            let factory = alias_factory(node);
            let callback = self.function_value_with_kind(
                &factory,
                parent,
                "generic_alias",
                &mut statements,
                span,
            )?;
            self.invoke_type_parameter_callback(callback, vec![], span)
        };
        let value = self.rooted(value, &mut statements, span);
        statements.push(self.store(alias_name(node), b::name(&value, span), parent, span));
        Ok(statements)
    }
    pub(super) fn generic_function_items(
        &mut self,
        node: &p::StmtFunctionDef,
        parent: &Scope,
        items: &mut Vec<Box<r::Item>>,
        kind: &str,
    ) -> Result<(), String> {
        let factory = function_factory(node, parent.class_name.as_deref(), kind);
        let scope = self.function_scope(&factory, parent);
        items.push(self.function_with_kind(&factory, parent, "generic_function")?);
        for param in &node.type_params {
            if let Some(bound) = bound_function(param) {
                items.push(self.function_with_kind(&bound, &scope, "type_bound")?);
                let bound_scope = self.function_scope(&bound, &scope);
                self.definition_items(&bound.body, &bound_scope, items)?;
            }
        }
        let inner = function_owner(&factory).unwrap();
        if kind == "async" {
            self.async_items(
                &p::StmtAsyncFunctionDef {
                    range: inner.range,
                    name: inner.name.clone(),
                    args: inner.args.clone(),
                    body: inner.body.clone(),
                    decorator_list: vec![],
                    returns: inner.returns.clone(),
                    type_comment: inner.type_comment.clone(),
                    type_params: vec![],
                },
                &scope,
                items,
            )
        } else {
            self.definition_items(&[p::Stmt::FunctionDef(inner.clone())], &scope, items)
        }
    }
    pub(super) fn generic_function_definition(
        &mut self,
        node: &p::StmtFunctionDef,
        parent: &Scope,
        binding: bool,
        kind: &str,
    ) -> Result<Vec<r::Stmt>, String> {
        let span = self.span(node);
        let mut statements = Vec::new();
        let decorators =
            self.evaluated_decorators(&node.decorator_list, parent, &mut statements)?;
        let mut values = Vec::new();
        let defaults = node
            .args
            .posonlyargs
            .iter()
            .chain(&node.args.args)
            .filter_map(|arg| arg.default.as_ref().map(|e| (**e).clone()))
            .collect::<Vec<_>>();
        if !defaults.is_empty() {
            let tuple = p::Expr::Tuple(p::ExprTuple {
                range: node.range,
                elts: defaults,
                ctx: p::ExprContext::Load,
            });
            let value = self.expression(&tuple, parent)?;
            let key = self.rooted(value, &mut statements, span);
            values.push(b::name(&key, span));
        }
        let kwargs = node
            .args
            .kwonlyargs
            .iter()
            .filter_map(|arg| {
                arg.default
                    .as_ref()
                    .map(|e| (parent.mangle(arg.def.arg.as_str()), (**e).clone()))
            })
            .collect::<Vec<_>>();
        if !kwargs.is_empty() {
            let dict = p::Expr::Dict(p::ExprDict {
                range: node.range,
                keys: kwargs
                    .iter()
                    .map(|(key, _)| {
                        Some(p::Expr::Constant(p::ExprConstant {
                            range: node.range,
                            value: p::Constant::Str(key.clone()),
                            kind: None,
                        }))
                    })
                    .collect(),
                values: kwargs.into_iter().map(|(_, e)| e).collect(),
            });
            let value = self.expression(&dict, parent)?;
            let key = self.rooted(value, &mut statements, span);
            values.push(b::name(&key, span));
        }
        let factory = function_factory(node, parent.class_name.as_deref(), kind);
        let callback = self.function_value_with_kind(
            &factory,
            parent,
            "generic_function",
            &mut statements,
            span,
        )?;
        let value = self.invoke_type_parameter_callback(callback, values, span);
        let value = self.decorated_value(value, decorators, &mut statements, span);
        if binding {
            statements.push(self.store(node.name.as_str(), value, parent, span));
        } else {
            statements.push(r::Stmt {
                id: r::DUMMY_NODE_ID,
                span,
                kind: r::StmtKind::Expr(value),
            });
        }
        Ok(statements)
    }
    pub(super) fn generic_class_items(
        &mut self,
        node: &p::StmtClassDef,
        parent: &Scope,
        items: &mut Vec<Box<r::Item>>,
    ) -> Result<(), String> {
        let factory = class_factory(node);
        let scope = self.function_scope(&factory, parent);
        items.push(self.function_with_kind(&factory, parent, "generic_class")?);
        for param in &node.type_params {
            if let Some(bound) = bound_function(param) {
                items.push(self.function_with_kind(&bound, &scope, "type_bound")?);
                let bound_scope = self.function_scope(&bound, &scope);
                self.definition_items(&bound.body, &bound_scope, items)?;
            }
        }
        self.definition_items(
            &[p::Stmt::ClassDef(owner(&factory).unwrap().clone())],
            &scope,
            items,
        )
    }
    pub(super) fn generic_class_definition(
        &mut self,
        node: &p::StmtClassDef,
        parent: &Scope,
    ) -> Result<Vec<r::Stmt>, String> {
        let span = self.span(node);
        let mut statements = Vec::new();
        let decorators =
            self.evaluated_decorators(&node.decorator_list, parent, &mut statements)?;
        let factory = class_factory(node);
        let function = self.function_value_with_kind(
            &factory,
            parent,
            "generic_class",
            &mut statements,
            span,
        )?;
        let value = self.invoke_type_parameter_callback(function, vec![], span);
        let value = self.decorated_value(value, decorators, &mut statements, span);
        statements.push(self.store(node.name.as_str(), value, parent, span));
        Ok(statements)
    }
    fn function_value_with_kind(
        &mut self,
        node: &p::StmtFunctionDef,
        parent: &Scope,
        kind: &str,
        statements: &mut Vec<r::Stmt>,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        // The existing constructor preserves defaults, captured cells, actual
        // globals/builtins and native code identity. Only its final expression
        // is wrapped as a block rather than stored in a Python namespace.
        let mut definition = self.function_definition_with_kind(node, parent, false, kind)?;
        let tail = definition
            .pop()
            .ok_or_else(|| "missing native type-parameter callback".to_owned())?;
        let r::StmtKind::Expr(value) = tail.kind else {
            return Err("invalid native callback expression".into());
        };
        definition.push(r::Stmt {
            id: r::DUMMY_NODE_ID,
            span,
            kind: r::StmtKind::Expr(value),
        });
        let value = b::block_expr(definition, None, span);
        let key = self.rooted(value, statements, span);
        Ok(b::name(&key, span))
    }
    fn invoke_type_parameter_callback(
        &mut self,
        callee: Box<r::Expr>,
        values: Vec<Box<r::Expr>>,
        span: Span,
    ) -> Box<r::Expr> {
        let handle = b::method(
            b::method(callee, "object", vec![], span),
            "expect",
            vec![b::lit_str("native type-parameter callback", span)],
            span,
        );
        let args = structure(
            "CallArgs",
            vec![(
                "arguments",
                vector(
                    values
                        .into_iter()
                        .map(|value| b::call(&path("Argument::Positional"), vec![value], span))
                        .collect(),
                    span,
                ),
            )],
            span,
        );
        let returned = self.temporary();
        b::block_expr(
            vec![b::binding(
                &returned,
                None,
                Some(b::try_expr(
                    b::method(b::name("heap", span), "call", vec![handle, args], span),
                    span,
                )),
                span,
            )],
            Some(b::try_expr(
                b::method(b::name(&returned, span), "get", vec![], span),
                span,
            )),
            span,
        )
    }
    pub(super) fn generic_parameter_body(
        &mut self,
        node: &p::StmtFunctionDef,
        scope: &Scope,
    ) -> Result<Vec<r::Stmt>, String> {
        let span = self.span(node);
        let mut body = Vec::new();
        for param in &node.type_params {
            let (key, kind, bound) = parameter(param);
            let mut bound_fn = b::name("None", span);
            let mut constraints_fn = b::name("None", span);
            if let Some(callback) = bound_function(param) {
                let value = self.function_value_with_kind(
                    &callback,
                    scope,
                    "type_bound",
                    &mut body,
                    self.span(param),
                )?;
                let handle = b::method(
                    b::method(value, "object", vec![], span),
                    "expect",
                    vec![b::lit_str("native lazy bound callback", span)],
                    span,
                );
                let callback = b::call("Some", vec![handle], span);
                if matches!(bound, Some(p::Expr::Tuple(_))) {
                    constraints_fn = callback;
                } else {
                    bound_fn = callback;
                }
            }
            let returned = self.temporary();
            body.push(b::binding(
                &returned,
                None,
                Some(b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "new_type_parameter",
                        vec![
                            b::lit_str(key, span),
                            b::name(&path(&format!("TypeParameterKind::{kind}")), span),
                            bound_fn,
                            constraints_fn,
                        ],
                        span,
                    ),
                    span,
                )),
                span,
            ));
            let value = b::try_expr(
                b::method(b::name(&returned, span), "get", vec![], span),
                span,
            );
            body.push(self.store(key, value, scope, span));
        }
        let tuple = p::Expr::Tuple(p::ExprTuple {
            range: node.range,
            elts: node
                .type_params
                .iter()
                .map(|p| name(parameter(p).0, p.range(), p::ExprContext::Load))
                .collect(),
            ctx: p::ExprContext::Load,
        });
        let value = self.expression(&tuple, scope)?;
        if let Some(alias) = alias_owner(node) {
            let tuple = self.rooted(value, &mut body, span);
            let value =
                self.type_alias_value(alias, scope, b::name(&tuple, span), &mut body, span)?;
            body.push(b::stmt(
                b::expr(r::ExprKind::Ret(Some(result(value, span))), span),
                span,
            ));
            return Ok(body);
        }
        if let Some(inner) = function_owner(node) {
            let tuple = self.rooted(value, &mut body, span);
            let kind = if node.type_comment.as_deref() == Some(ASYNC_FACTORY) {
                "async"
            } else {
                suspension_analysis::sync_factory_kind(inner)
            };
            let function = self.function_value_with_kind(inner, scope, kind, &mut body, span)?;
            let function = self.rooted(function, &mut body, span);
            for (attribute, key) in [
                ("__type_params__", Some(tuple)),
                (
                    "__defaults__",
                    scope
                        .locals
                        .contains(".defaults")
                        .then(|| ".defaults".into()),
                ),
                (
                    "__kwdefaults__",
                    scope
                        .locals
                        .contains(".kwdefaults")
                        .then(|| ".kwdefaults".into()),
                ),
            ] {
                if let Some(key) = key {
                    let value = if key.starts_with('.') {
                        self.load(&key, scope, span)
                    } else {
                        b::method(b::name(&key, span), "clone", vec![], span)
                    };
                    body.push(b::stmt(
                        b::try_expr(
                            b::method(
                                b::name("heap", span),
                                "set_attribute",
                                vec![
                                    b::method(b::name(&function, span), "clone", vec![], span),
                                    b::lit_str(attribute, span),
                                    value,
                                ],
                                span,
                            ),
                            span,
                        ),
                        span,
                    ));
                }
            }
            body.push(b::stmt(
                b::expr(
                    r::ExprKind::Ret(Some(result(b::name(&function, span), span))),
                    span,
                ),
                span,
            ));
            return Ok(body);
        }
        body.push(self.store(".type_params", value, scope, span));
        let params = self.load(".type_params", scope, span);
        let handle = b::method(
            b::method(params, "object", vec![], span),
            "expect",
            vec![b::lit_str("type parameter tuple", span)],
            span,
        );
        let returned = self.temporary();
        body.push(b::binding(
            &returned,
            None,
            Some(b::try_expr(
                b::method(
                    b::name("heap", span),
                    "type_parameter_generic_base",
                    vec![handle],
                    span,
                ),
                span,
            )),
            span,
        ));
        body.push(self.store(
            ".generic_base",
            b::try_expr(
                b::method(b::name(&returned, span), "get", vec![], span),
                span,
            ),
            scope,
            span,
        ));
        let (class_statements, value) = self.class_value(
            owner(node).ok_or_else(|| "missing generic class body".to_owned())?,
            scope,
        )?;
        body.extend(class_statements);
        body.push(b::stmt(
            b::expr(r::ExprKind::Ret(Some(result(value, span))), span),
            span,
        ));
        Ok(body)
    }
    pub(super) fn type_bound_body(
        &mut self,
        node: &p::StmtFunctionDef,
        scope: &Scope,
    ) -> Result<Vec<r::Stmt>, String> {
        let span = self.span(node);
        let format = self.load(".format", scope, span);
        let greater = b::try_expr(
            b::call(
                &path("compare_values"),
                vec![
                    self.heap_ref(span),
                    format,
                    b::call(&path("Value::from"), vec![b::lit_int(2, span)], span),
                    b::name(&path("Comparison::Greater"), span),
                ],
                span,
            ),
            span,
        );
        let condition = b::try_expr(
            b::call(
                &path("truthy"),
                vec![self.heap_ref(span), b::borrow(greater, span)],
                span,
            ),
            span,
        );
        let exception = b::try_expr(
            b::method(
                b::name("heap", span),
                "builtin_exception",
                vec![
                    b::name(&path("BuiltinType::NotImplementedError"), span),
                    vector(vec![], span),
                    b::name("None", span),
                ],
                span,
            ),
            span,
        );
        let error = b::try_expr(
            b::method(b::name("heap", span), "raise", vec![exception], span),
            span,
        );
        let early = b::expr(
            r::ExprKind::Ret(Some(b::call("Err", vec![error], span))),
            span,
        );
        let check = b::stmt(
            b::expr(
                r::ExprKind::If(condition, b::block(vec![b::stmt(early, span)], span), None),
                span,
            ),
            span,
        );
        let Some(p::Stmt::Return(p::StmtReturn {
            value: Some(value), ..
        })) = node.body.first()
        else {
            return Err("missing native bound expression".into());
        };
        let value = self.expression(value, scope)?;
        Ok(vec![
            check,
            b::stmt(
                b::expr(r::ExprKind::Ret(Some(result(value, span))), span),
                span,
            ),
        ])
    }
}
