//! Whole-project specialization of typed Python templates, before concrete
//! checking. Each instance has its own AST ranges; diagnostics retain the
//! template's original source position.
use std::collections::{BTreeMap, BTreeSet, VecDeque};

use p::{
    Ranged,
    text_size::{TextRange, TextSize},
};
use rustpython_ast::{Fold, Visitor, fold};
use rustpython_parser::{Parse, ast as p};

#[derive(Clone, Debug)]
pub struct Origin {
    pub start: u32,
    pub end: u32,
    pub original: u32,
}

pub fn source_offset(origins: &[Origin], offset: u32) -> u32 {
    origins
        .iter()
        .find(|item| item.start <= offset && offset <= item.end)
        .map_or(offset, |item| item.original + offset - item.start)
}

#[derive(Clone, Debug)]
pub struct Error {
    pub offset: u32,
    pub message: String,
}

#[derive(Clone)]
struct Parameter {
    name: String,
    bound: Option<p::Expr>,
}

#[derive(Clone)]
struct Template {
    definition: p::Stmt,
    parameters: Vec<Parameter>,
    class: bool,
}

struct Instance {
    template: String,
    arguments: Vec<p::Expr>,
    name: String,
    definition: Option<p::Stmt>,
}

pub struct Expansion {
    pub body: p::Suite,
    pub origins: Vec<Origin>,
    pub instances: BTreeMap<String, String>,
}

pub fn expand(body: p::Suite, source_length: u32) -> Result<Expansion, Error> {
    let mut templates = BTreeMap::new();
    let mut declarations = BTreeMap::new();
    let mut functions = BTreeMap::new();
    let mut class_fields = BTreeMap::new();
    let mut bases = BTreeMap::new();
    for statement in &body {
        let (name, parameters, class) = match statement {
            p::Stmt::FunctionDef(f) => {
                functions.insert(f.name.to_string(), ((*f.args).clone(), f.returns.clone()));
                (f.name.to_string(), &f.type_params, false)
            }
            p::Stmt::AsyncFunctionDef(f) => {
                functions.insert(f.name.to_string(), ((*f.args).clone(), f.returns.clone()));
                (f.name.to_string(), &f.type_params, false)
            }
            p::Stmt::ClassDef(c) => {
                let mut fields = BTreeMap::new();
                collect_fields(&c.body, &mut fields);
                class_fields.insert(c.name.to_string(), fields);
                bases.insert(
                    c.name.to_string(),
                    c.bases
                        .iter()
                        .filter_map(name_of)
                        .map(str::to_owned)
                        .collect::<Vec<_>>(),
                );
                (c.name.to_string(), &c.type_params, true)
            }
            _ => continue,
        };
        if parameters.is_empty() {
            continue;
        }
        let parameters = parameters
            .iter()
            .map(|parameter| match parameter {
                p::TypeParam::TypeVar(v) => Ok(Parameter {
                    name: v.name.to_string(),
                    bound: v.bound.as_deref().cloned(),
                }),
                _ => Err(Error {
                    offset: parameter.start().into(),
                    message: "variadic type parameters require a fixed arity at this boundary"
                        .into(),
                }),
            })
            .collect::<Result<Vec<_>, _>>()?;
        if templates
            .insert(
                name.clone(),
                Template {
                    definition: statement.clone(),
                    parameters,
                    class,
                },
            )
            .is_some()
        {
            return Err(Error {
                offset: statement.start().into(),
                message: format!("generic '{name}' is already defined"),
            });
        }
    }
    if templates.is_empty() {
        return Ok(Expansion {
            body,
            origins: vec![],
            instances: BTreeMap::new(),
        });
    }
    collect_declarations(&body, &mut declarations);
    let mut rewriter = Rewriter {
        templates,
        functions,
        class_fields,
        bases,
        scopes: vec![declarations],
        instances: vec![],
        cache: BTreeMap::new(),
        pending: VecDeque::new(),
        origins: vec![],
        next_range: source_length + 1,
        expected: None,
        current_class: None,
        results: vec![],
    };
    // Defaults belong to a definition, including definitions that are never
    // called. Share one evaluated value across all native specializations.
    let mut initializers = BTreeMap::new();
    for name in rewriter.templates.keys().cloned().collect::<Vec<_>>() {
        let mut template = rewriter.templates[&name].clone();
        let parameters = template
            .parameters
            .iter()
            .map(|p| p.name.clone())
            .collect::<BTreeSet<_>>();
        let arguments = match &mut template.definition {
            p::Stmt::FunctionDef(f) => Some(f.args.as_mut()),
            p::Stmt::AsyncFunctionDef(f) => Some(f.args.as_mut()),
            _ => None,
        };
        let mut declarations = Vec::new();
        if let Some(arguments) = arguments {
            for (index, parameter) in arguments
                .posonlyargs
                .iter_mut()
                .chain(&mut arguments.args)
                .chain(&mut arguments.kwonlyargs)
                .enumerate()
            {
                let Some(default) = parameter.default.take() else {
                    continue;
                };
                let default = rewriter.fold_expr(*default)?;
                let ty = rewriter.type_of(&default).or_else(|| parameter.def.annotation.as_deref().filter(|annotation| !contains_parameters(annotation, &parameters)).cloned())
                    .ok_or_else(|| rewriter.error(&default, "a generic default needs a concrete, inferable type to preserve its shared definition-time value"))?;
                let variable = format!("{name}__default_{index}");
                let range = default.range();
                let mut target = named(&variable, range);
                if let p::Expr::Name(n) = &mut target {
                    n.ctx = p::ExprContext::Store;
                }
                declarations.push(p::Stmt::AnnAssign(p::StmtAnnAssign {
                    range,
                    target: Box::new(target),
                    annotation: Box::new(Stamp(range).fold_expr(ty.clone())?),
                    value: Some(Box::new(default)),
                    simple: true,
                }));
                rewriter.scopes[0].insert(variable.clone(), ty);
                parameter.default = Some(Box::new(named(&variable, range)));
            }
        }
        initializers.insert(name.clone(), declarations);
        rewriter.templates.insert(name, template);
    }
    let mut rewritten = Vec::new();
    for statement in &body {
        if template_name(statement).is_some_and(|name| rewriter.templates.contains_key(name)) {
            rewritten.push(statement.clone());
        } else {
            rewritten.push(rewriter.fold_stmt(statement.clone())?);
        }
    }
    while let Some(index) = rewriter.pending.pop_front() {
        if rewriter.instances.len() > 1024 {
            return Err(Error {
                offset: 0,
                message:
                    "generic specialization does not converge (more than 1024 concrete instances)"
                        .into(),
            });
        }
        let instance = &rewriter.instances[index];
        let template = rewriter.templates[&instance.template].clone();
        let bindings = template
            .parameters
            .iter()
            .map(|p| p.name.clone())
            .zip(instance.arguments.clone())
            .collect();
        let name = instance.name.clone();
        let start = u32::from(template.definition.start());
        let end = u32::from(template.definition.end());
        let new_start = rewriter.next_range;
        rewriter.next_range += end - start + 2;
        rewriter.origins.push(Origin {
            start: new_start,
            end: new_start + end - start,
            original: start,
        });
        let mut substitute = Substitute {
            bindings,
            shift: i64::from(new_start) - i64::from(start),
        };
        let mut definition = substitute.fold_stmt(template.definition)?;
        rename_definition(&mut definition, &name);
        if let p::Stmt::FunctionDef(f) = &definition {
            rewriter
                .functions
                .insert(name.clone(), ((*f.args).clone(), f.returns.clone()));
        }
        if let p::Stmt::AsyncFunctionDef(f) = &definition {
            rewriter
                .functions
                .insert(name.clone(), ((*f.args).clone(), f.returns.clone()));
        }
        if let p::Stmt::ClassDef(c) = &definition {
            let mut fields = BTreeMap::new();
            collect_fields(&c.body, &mut fields);
            rewriter.class_fields.insert(name.clone(), fields);
        }
        let previous = rewriter.current_class.take();
        if template.class {
            rewriter.current_class = Some((instance.template.clone(), name));
        }
        let definition = rewriter.fold_stmt(definition)?;
        rewriter.current_class = previous;
        rewriter.instances[index].definition = Some(definition);
    }
    let mut output = Vec::new();
    for statement in rewritten {
        if let Some(name) =
            template_name(&statement).filter(|name| rewriter.templates.contains_key(*name))
        {
            output.extend(initializers.remove(name).unwrap_or_default());
            for instance in &rewriter.instances {
                if instance.template == name {
                    output.push(
                        instance
                            .definition
                            .clone()
                            .expect("processed specialization"),
                    );
                }
            }
            let range = statement.range();
            let marker = format!("_pyrust_generic_defined_{name}");
            let mut target = named(&marker, range);
            if let p::Expr::Name(target) = &mut target {
                target.ctx = p::ExprContext::Store;
            }
            output.push(p::Stmt::AnnAssign(p::StmtAnnAssign {
                range,
                target: Box::new(target),
                annotation: Box::new(named("bool", range)),
                value: Some(Box::new(p::Expr::Constant(p::ExprConstant {
                    range,
                    value: p::Constant::Bool(true),
                    kind: None,
                }))),
                simple: true,
            }));
        } else {
            output.push(statement);
        }
    }
    let instances = rewriter
        .instances
        .iter()
        .map(|instance| {
            (
                instance.name.clone(),
                format!(
                    "{}[{}]",
                    instance.template,
                    instance
                        .arguments
                        .iter()
                        .map(type_key)
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            )
        })
        .collect();
    Ok(Expansion {
        body: output,
        origins: rewriter.origins,
        instances,
    })
}

struct Rewriter {
    templates: BTreeMap<String, Template>,
    functions: BTreeMap<String, (p::Arguments, Option<Box<p::Expr>>)>,
    class_fields: BTreeMap<String, BTreeMap<String, p::Expr>>,
    bases: BTreeMap<String, Vec<String>>,
    scopes: Vec<BTreeMap<String, p::Expr>>,
    instances: Vec<Instance>,
    cache: BTreeMap<(String, Vec<String>), usize>,
    pending: VecDeque<usize>,
    origins: Vec<Origin>,
    next_range: u32,
    expected: Option<p::Expr>,
    current_class: Option<(String, String)>,
    results: Vec<Option<p::Expr>>,
}

impl Rewriter {
    fn error(&self, node: &impl Ranged, message: impl Into<String>) -> Error {
        Error {
            offset: source_offset(&self.origins, node.start().into()),
            message: message.into(),
        }
    }

    fn instantiate(
        &mut self,
        name: &str,
        arguments: Vec<p::Expr>,
        range: TextRange,
    ) -> Result<p::Expr, Error> {
        let arguments = arguments
            .into_iter()
            .map(|argument| self.fold_expr(argument))
            .collect::<Result<Vec<_>, _>>()?;
        let template = self.templates[name].clone();
        if arguments.len() != template.parameters.len() {
            return Err(Error {
                offset: source_offset(&self.origins, range.start().into()),
                message: format!(
                    "generic '{name}' expects {} type arguments, found {}",
                    template.parameters.len(),
                    arguments.len()
                ),
            });
        }
        for (parameter, actual) in template.parameters.iter().zip(&arguments) {
            if let Some(bound) = &parameter.bound {
                if !self.satisfies(actual, bound) {
                    return Err(self.error(
                        actual,
                        format!(
                            "type {} does not satisfy bound {} of {}",
                            type_key(actual),
                            type_key(bound),
                            parameter.name
                        ),
                    ));
                }
            }
        }
        let key = (
            name.to_owned(),
            arguments.iter().map(type_key).collect::<Vec<_>>(),
        );
        let index = if let Some(index) = self.cache.get(&key) {
            *index
        } else {
            let index = self.instances.len();
            let native = format!("{name}__specialized_{index}");
            self.instances.push(Instance {
                template: name.to_owned(),
                arguments,
                name: native,
                definition: None,
            });
            self.cache.insert(key, index);
            self.pending.push_back(index);
            index
        };
        Ok(named(&self.instances[index].name, range))
    }

    fn satisfies(&self, actual: &p::Expr, bound: &p::Expr) -> bool {
        if type_key(actual) == type_key(bound) {
            return true;
        }
        match bound {
            p::Expr::BinOp(b) if b.op == p::Operator::BitOr => {
                self.satisfies(actual, &b.left) || self.satisfies(actual, &b.right)
            }
            p::Expr::Tuple(t) => t.elts.iter().any(|bound| self.satisfies(actual, bound)),
            _ => match (name_of(actual), name_of(bound)) {
                (Some(actual), Some(bound)) => self.bases.get(actual).is_some_and(|bases| {
                    bases.iter().any(|base| {
                        base == bound
                            || self.satisfies(
                                &named(base, actual_range(actual)),
                                &named(bound, actual_range(bound)),
                            )
                    })
                }),
                _ => false,
            },
        }
    }

    fn infer_call(
        &mut self,
        call: &p::ExprCall,
        name: &str,
        expected: Option<&p::Expr>,
    ) -> Result<p::Expr, Error> {
        let template = self.templates[name].clone();
        let arguments = match &template.definition {
            p::Stmt::FunctionDef(f) => Some(f.args.as_ref()),
            p::Stmt::AsyncFunctionDef(f) => Some(f.args.as_ref()),
            p::Stmt::ClassDef(c) => c.body.iter().find_map(|s| match s {
                p::Stmt::FunctionDef(f) if f.name.as_str() == "__init__" => Some(f.args.as_ref()),
                _ => None,
            }),
            _ => None,
        };
        let parameters = template
            .parameters
            .iter()
            .map(|p| p.name.clone())
            .collect::<BTreeSet<_>>();
        let mut bindings = BTreeMap::new();
        if let Some(arguments) = arguments {
            let positional = arguments
                .posonlyargs
                .iter()
                .chain(&arguments.args)
                .skip(usize::from(template.class))
                .collect::<Vec<_>>();
            for (index, actual) in call.args.iter().enumerate() {
                if let (Some(parameter), Some(actual)) = (
                    positional
                        .get(index)
                        .and_then(|p| p.def.annotation.as_deref()),
                    self.type_of(actual),
                ) {
                    self.unify(parameter, &actual, &parameters, &mut bindings)?;
                }
            }
            for keyword in &call.keywords {
                if let Some(parameter) = arguments
                    .posonlyargs
                    .iter()
                    .chain(&arguments.args)
                    .chain(&arguments.kwonlyargs)
                    .find(|p| keyword.arg.as_ref() == Some(&p.def.arg))
                {
                    if let (Some(pattern), Some(actual)) = (
                        parameter.def.annotation.as_deref(),
                        self.type_of(&keyword.value),
                    ) {
                        self.unify(pattern, &actual, &parameters, &mut bindings)?;
                    }
                }
            }
        }
        if let Some(expected) = expected {
            if template.class {
                if let p::Expr::Subscript(s) = expected {
                    if name_of(&s.value) == Some(name) {
                        for (parameter, actual) in
                            template.parameters.iter().zip(type_arguments(&s.slice))
                        {
                            self.unify(
                                &named(&parameter.name, actual.range()),
                                &actual,
                                &parameters,
                                &mut bindings,
                            )?;
                        }
                    }
                }
            } else {
                let result = match &template.definition {
                    p::Stmt::FunctionDef(f) => f.returns.as_deref(),
                    p::Stmt::AsyncFunctionDef(f) => f.returns.as_deref(),
                    _ => None,
                };
                if let Some(result) = result {
                    self.unify(result, expected, &parameters, &mut bindings)?;
                }
            }
        }
        let arguments = template
            .parameters
            .iter()
            .map(|parameter| {
                bindings.get(&parameter.name).cloned().ok_or_else(|| {
                    self.error(
                        call,
                        format!(
                            "cannot infer type parameter '{}' of '{name}'; specify {name}[...]",
                            parameter.name
                        ),
                    )
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.instantiate(name, arguments, call.func.range())
    }

    fn unify(
        &self,
        pattern: &p::Expr,
        actual: &p::Expr,
        parameters: &BTreeSet<String>,
        bindings: &mut BTreeMap<String, p::Expr>,
    ) -> Result<(), Error> {
        let pattern = crate::frontend::ownership_annotation(pattern)
            .and_then(Result::ok)
            .map_or(pattern, |(ty, _)| ty);
        let actual = crate::frontend::ownership_annotation(actual)
            .and_then(Result::ok)
            .map_or(actual, |(ty, _)| ty);
        if let Some(instance) = name_of(actual)
            .filter(|_| matches!(pattern, p::Expr::Subscript(_)))
            .and_then(|name| self.instances.iter().find(|instance| instance.name == name))
        {
            if self.templates[&instance.template].class {
                let arguments = if instance.arguments.len() == 1 {
                    instance.arguments[0].clone()
                } else {
                    p::Expr::Tuple(p::ExprTuple {
                        range: actual.range(),
                        elts: instance.arguments.clone(),
                        ctx: p::ExprContext::Load,
                    })
                };
                return self.unify(
                    pattern,
                    &subscript(&instance.template, arguments, actual.range()),
                    parameters,
                    bindings,
                );
            }
        }
        if let Some(name) = name_of(pattern).filter(|name| parameters.contains(*name)) {
            if let Some(previous) = bindings.get(name) {
                if type_key(previous) != type_key(actual) {
                    return Err(self.error(
                        actual,
                        format!(
                            "conflicting inferred types {} and {} for {name}",
                            type_key(previous),
                            type_key(actual)
                        ),
                    ));
                }
            } else {
                bindings.insert(name.to_owned(), actual.clone());
            }
            return Ok(());
        }
        match (pattern, actual) {
            (p::Expr::Subscript(pattern), p::Expr::Subscript(actual))
                if type_key(&pattern.value) == type_key(&actual.value) =>
            {
                self.unify(&pattern.slice, &actual.slice, parameters, bindings)
            }
            (p::Expr::Tuple(pattern), p::Expr::Tuple(actual))
                if pattern.elts.len() == actual.elts.len() =>
            {
                for (pattern, actual) in pattern.elts.iter().zip(&actual.elts) {
                    self.unify(pattern, actual, parameters, bindings)?;
                }
                Ok(())
            }
            (p::Expr::List(pattern), p::Expr::List(actual))
                if pattern.elts.len() == actual.elts.len() =>
            {
                for (pattern, actual) in pattern.elts.iter().zip(&actual.elts) {
                    self.unify(pattern, actual, parameters, bindings)?;
                }
                Ok(())
            }
            _ => Ok(()), // The concrete checker diagnoses incompatible non-parameters.
        }
    }

    fn type_of(&self, expression: &p::Expr) -> Option<p::Expr> {
        let range = expression.range();
        match expression {
            p::Expr::Name(n) => self
                .scopes
                .iter()
                .rev()
                .find_map(|scope| scope.get(n.id.as_str()))
                .cloned(),
            p::Expr::Constant(c) => Some(named(
                match &c.value {
                    p::Constant::Int(_) => "int",
                    p::Constant::Float(_) => "float",
                    p::Constant::Bool(_) => "bool",
                    p::Constant::Str(_) => "str",
                    p::Constant::None => "None",
                    _ => return None,
                },
                range,
            )),
            p::Expr::List(l) => Some(subscript("list", self.type_of(l.elts.first()?)?, range)),
            p::Expr::Set(l) => Some(subscript("set", self.type_of(l.elts.first()?)?, range)),
            p::Expr::Tuple(t) => Some(subscript(
                "tuple",
                p::Expr::Tuple(p::ExprTuple {
                    range,
                    elts: t
                        .elts
                        .iter()
                        .map(|e| self.type_of(e))
                        .collect::<Option<_>>()?,
                    ctx: p::ExprContext::Load,
                }),
                range,
            )),
            p::Expr::Dict(d) => Some(subscript(
                "dict",
                p::Expr::Tuple(p::ExprTuple {
                    range,
                    elts: vec![
                        self.type_of(d.keys.first()?.as_ref()?)?,
                        self.type_of(d.values.first()?)?,
                    ],
                    ctx: p::ExprContext::Load,
                }),
                range,
            )),
            p::Expr::Call(c) => {
                let name = name_of(&c.func)?;
                if self.class_fields.contains_key(name) {
                    Some(named(name, range))
                } else if matches!(name, "int" | "float" | "str" | "bool") {
                    Some(named(name, range))
                } else {
                    self.functions.get(name)?.1.as_deref().cloned()
                }
            }
            p::Expr::Attribute(a) => {
                let receiver = self.type_of(&a.value)?;
                self.class_fields
                    .get(name_of(&receiver)?)?
                    .get(a.attr.as_str())
                    .cloned()
            }
            p::Expr::Subscript(s) => {
                let ty = self.type_of(&s.value)?;
                let p::Expr::Subscript(ty) = ty else {
                    return None;
                };
                match name_of(&ty.value)? {
                    "list" | "set" => Some(*ty.slice),
                    "dict" => type_arguments(&ty.slice).get(1).cloned(),
                    _ => None,
                }
            }
            p::Expr::BinOp(b) => {
                if b.op == p::Operator::Div {
                    Some(named("float", range))
                } else {
                    self.type_of(&b.left)
                }
            }
            p::Expr::UnaryOp(u) => self.type_of(&u.operand),
            p::Expr::Compare(_) | p::Expr::BoolOp(_) => Some(named("bool", range)),
            p::Expr::IfExp(i) => self.type_of(&i.body),
            _ => None,
        }
    }

    fn push_function_scope(&mut self, args: &p::Arguments, body: &[p::Stmt]) -> Result<(), Error> {
        let mut scope = BTreeMap::new();
        collect_declarations(body, &mut scope);
        for parameter in args
            .posonlyargs
            .iter()
            .chain(&args.args)
            .chain(&args.kwonlyargs)
        {
            if let Some(annotation) = &parameter.def.annotation {
                scope.insert(
                    parameter.def.arg.to_string(),
                    self.annotation(*annotation.clone())?,
                );
            }
        }
        if let Some((_, class)) = &self.current_class {
            if let Some(receiver) = args.posonlyargs.first().or_else(|| args.args.first()) {
                scope
                    .entry(receiver.def.arg.to_string())
                    .or_insert_with(|| named(class, receiver.def.range));
            }
        }
        self.scopes.push(scope);
        Ok(())
    }
    fn annotation(&mut self, expression: p::Expr) -> Result<p::Expr, Error> {
        if let p::Expr::Constant(c) = &expression {
            if let p::Constant::Str(text) = &c.value {
                let parsed = p::Expr::parse(text, "<generic annotation>")
                    .map_err(|error| self.error(c, error.to_string()))?;
                return self.fold_expr(Stamp(c.range).fold_expr(parsed)?);
            }
        }
        self.fold_expr(expression)
    }
}

impl Fold<TextRange> for Rewriter {
    type TargetU = TextRange;
    type Error = Error;
    type UserContext = ();
    fn will_map_user(&mut self, _: &TextRange) {}
    fn map_user(&mut self, range: TextRange, _: ()) -> Result<TextRange, Error> {
        Ok(range)
    }

    fn fold_arg(&mut self, mut node: p::Arg) -> Result<p::Arg, Error> {
        node.annotation = node
            .annotation
            .map(|value| self.annotation(*value).map(Box::new))
            .transpose()?;
        Ok(node)
    }
    fn fold_stmt_function_def(
        &mut self,
        mut node: p::StmtFunctionDef,
    ) -> Result<p::StmtFunctionDef, Error> {
        self.push_function_scope(&node.args, &node.body)?;
        node.returns = node
            .returns
            .map(|value| self.annotation(*value).map(Box::new))
            .transpose()?;
        self.results.push(node.returns.as_deref().cloned());
        let result = fold::fold_stmt_function_def(self, node);
        self.scopes.pop();
        self.results.pop();
        result
    }
    fn fold_stmt_async_function_def(
        &mut self,
        mut node: p::StmtAsyncFunctionDef,
    ) -> Result<p::StmtAsyncFunctionDef, Error> {
        self.push_function_scope(&node.args, &node.body)?;
        node.returns = node
            .returns
            .map(|value| self.annotation(*value).map(Box::new))
            .transpose()?;
        self.results.push(node.returns.as_deref().cloned());
        let result = fold::fold_stmt_async_function_def(self, node);
        self.scopes.pop();
        self.results.pop();
        result
    }
    fn fold_stmt_class_def(&mut self, node: p::StmtClassDef) -> Result<p::StmtClassDef, Error> {
        let previous = self.current_class.clone();
        if self
            .current_class
            .as_ref()
            .is_none_or(|(_, specialized)| specialized != node.name.as_str())
        {
            self.current_class = Some((node.name.to_string(), node.name.to_string()));
        }
        let result = fold::fold_stmt_class_def(self, node);
        self.current_class = previous;
        result
    }
    fn fold_stmt_ann_assign(
        &mut self,
        mut node: p::StmtAnnAssign,
    ) -> Result<p::StmtAnnAssign, Error> {
        let expected = *node.annotation.clone();
        node.target = Box::new(self.fold_expr(*node.target)?);
        node.annotation = Box::new(self.annotation(*node.annotation)?);
        if let p::Expr::Name(name) = &*node.target {
            self.scopes
                .last_mut()
                .unwrap()
                .insert(name.id.to_string(), *node.annotation.clone());
        }
        if let Some(value) = node.value {
            self.expected = Some(expected);
            node.value = Some(Box::new(self.fold_expr(*value)?));
            self.expected = None;
        }
        Ok(node)
    }
    fn fold_stmt_return(&mut self, mut node: p::StmtReturn) -> Result<p::StmtReturn, Error> {
        if let Some(value) = node.value {
            self.expected = self.results.last().cloned().flatten();
            node.value = Some(Box::new(self.fold_expr(*value)?));
            self.expected = None;
        }
        Ok(node)
    }
    fn fold_expr(&mut self, expression: p::Expr) -> Result<p::Expr, Error> {
        let expected = self.expected.take();
        match expression {
            p::Expr::Subscript(mut s)
                if name_of(&s.value).is_some_and(|name| self.templates.contains_key(name)) =>
            {
                let name = name_of(&s.value).unwrap().to_owned();
                s.slice = Box::new(self.fold_expr(*s.slice)?);
                self.instantiate(&name, type_arguments(&s.slice), s.range)
            }
            p::Expr::Call(mut c) => {
                c.args = c
                    .args
                    .into_iter()
                    .map(|e| self.fold_expr(e))
                    .collect::<Result<_, _>>()?;
                for keyword in &mut c.keywords {
                    keyword.value = self.fold_expr(keyword.value.clone())?;
                }
                if let Some(name) = name_of(&c.func)
                    .filter(|name| self.templates.contains_key(*name))
                    .map(str::to_owned)
                {
                    c.func = Box::new(self.infer_call(&c, &name, expected.as_ref())?);
                } else {
                    c.func = Box::new(self.fold_expr(*c.func)?);
                }
                Ok(p::Expr::Call(c))
            }
            p::Expr::Name(name)
                if self
                    .current_class
                    .as_ref()
                    .is_some_and(|(original, specialized)| {
                        original != specialized && original == name.id.as_str()
                    }) =>
            {
                Ok(named(&self.current_class.as_ref().unwrap().1, name.range))
            }
            other => fold::fold_expr(self, other),
        }
    }
}

struct Substitute {
    bindings: BTreeMap<String, p::Expr>,
    shift: i64,
}

impl Fold<TextRange> for Substitute {
    type TargetU = TextRange;
    type Error = Error;
    type UserContext = ();
    fn will_map_user(&mut self, _: &TextRange) {}
    fn map_user(&mut self, range: TextRange, _: ()) -> Result<TextRange, Error> {
        Ok(TextRange::new(
            TextSize::from((i64::from(u32::from(range.start())) + self.shift) as u32),
            TextSize::from((i64::from(u32::from(range.end())) + self.shift) as u32),
        ))
    }
    fn fold_expr(&mut self, expression: p::Expr) -> Result<p::Expr, Error> {
        if let p::Expr::Name(name) = &expression {
            if let Some(value) = self.bindings.get(name.id.as_str()).cloned() {
                let range = self.map_user(name.range, ())?;
                return Stamp(range).fold_expr(value);
            }
        }
        fold::fold_expr(self, expression)
    }
    fn fold_arg(&mut self, node: p::Arg) -> Result<p::Arg, Error> {
        let mut node = fold::fold_arg(self, node)?;
        node.annotation = node
            .annotation
            .map(|a| self.quoted_annotation(*a).map(Box::new))
            .transpose()?;
        Ok(node)
    }
    fn fold_stmt_ann_assign(&mut self, node: p::StmtAnnAssign) -> Result<p::StmtAnnAssign, Error> {
        let mut node = fold::fold_stmt_ann_assign(self, node)?;
        node.annotation = Box::new(self.quoted_annotation(*node.annotation)?);
        Ok(node)
    }
    fn fold_stmt_function_def(
        &mut self,
        node: p::StmtFunctionDef,
    ) -> Result<p::StmtFunctionDef, Error> {
        let mut node = fold::fold_stmt_function_def(self, node)?;
        node.returns = node
            .returns
            .map(|a| self.quoted_annotation(*a).map(Box::new))
            .transpose()?;
        Ok(node)
    }
    fn fold_stmt_async_function_def(
        &mut self,
        node: p::StmtAsyncFunctionDef,
    ) -> Result<p::StmtAsyncFunctionDef, Error> {
        let mut node = fold::fold_stmt_async_function_def(self, node)?;
        node.returns = node
            .returns
            .map(|a| self.quoted_annotation(*a).map(Box::new))
            .transpose()?;
        Ok(node)
    }
}

impl Substitute {
    fn quoted_annotation(&self, expression: p::Expr) -> Result<p::Expr, Error> {
        if let p::Expr::Constant(c) = &expression {
            if let p::Constant::Str(text) = &c.value {
                let parsed =
                    p::Expr::parse(text, "<generic annotation>").map_err(|error| Error {
                        offset: c.start().into(),
                        message: error.to_string(),
                    })?;
                let expression = Substitute {
                    bindings: self.bindings.clone(),
                    shift: 0,
                }
                .fold_expr(parsed)?;
                return Stamp(c.range).fold_expr(expression);
            }
        }
        Ok(expression)
    }
}

struct Stamp(TextRange);
impl Fold<TextRange> for Stamp {
    type TargetU = TextRange;
    type Error = Error;
    type UserContext = ();
    fn will_map_user(&mut self, _: &TextRange) {}
    fn map_user(&mut self, _: TextRange, _: ()) -> Result<TextRange, Error> {
        Ok(self.0)
    }
}

fn template_name(statement: &p::Stmt) -> Option<&str> {
    match statement {
        p::Stmt::FunctionDef(f) => Some(f.name.as_str()),
        p::Stmt::AsyncFunctionDef(f) => Some(f.name.as_str()),
        p::Stmt::ClassDef(c) => Some(c.name.as_str()),
        _ => None,
    }
}
fn rename_definition(statement: &mut p::Stmt, name: &str) {
    match statement {
        p::Stmt::FunctionDef(f) => {
            f.name = name.into();
            f.type_params.clear();
        }
        p::Stmt::AsyncFunctionDef(f) => {
            f.name = name.into();
            f.type_params.clear();
        }
        p::Stmt::ClassDef(c) => {
            c.name = name.into();
            c.type_params.clear();
        }
        _ => unreachable!(),
    }
}
fn named(name: &str, range: TextRange) -> p::Expr {
    p::Expr::Name(p::ExprName {
        range,
        id: name.into(),
        ctx: p::ExprContext::Load,
    })
}
fn subscript(name: &str, value: p::Expr, range: TextRange) -> p::Expr {
    p::Expr::Subscript(p::ExprSubscript {
        range,
        value: Box::new(named(name, range)),
        slice: Box::new(value),
        ctx: p::ExprContext::Load,
    })
}
fn name_of(expression: &p::Expr) -> Option<&str> {
    if let p::Expr::Name(n) = expression {
        Some(n.id.as_str())
    } else {
        None
    }
}
fn type_arguments(expression: &p::Expr) -> Vec<p::Expr> {
    match expression {
        p::Expr::Tuple(t) => t.elts.clone(),
        other => vec![other.clone()],
    }
}
fn type_key(expression: &p::Expr) -> String {
    expression.to_string()
}
fn actual_range(_: &str) -> TextRange {
    TextRange::empty(TextSize::from(0))
}
fn contains_parameters(expression: &p::Expr, parameters: &BTreeSet<String>) -> bool {
    struct Names<'a> {
        parameters: &'a BTreeSet<String>,
        found: bool,
    }
    impl Visitor for Names<'_> {
        fn visit_expr_name(&mut self, node: p::ExprName) {
            self.found |= self.parameters.contains(node.id.as_str());
        }
    }
    let mut names = Names {
        parameters,
        found: false,
    };
    names.visit_expr(expression.clone());
    names.found
}

fn collect_declarations(body: &[p::Stmt], values: &mut BTreeMap<String, p::Expr>) {
    struct Declarations<'a>(&'a mut BTreeMap<String, p::Expr>);
    impl Visitor for Declarations<'_> {
        fn visit_stmt_ann_assign(&mut self, node: p::StmtAnnAssign) {
            if let p::Expr::Name(name) = *node.target {
                self.0.insert(name.id.to_string(), *node.annotation);
            }
        }
        fn visit_stmt_function_def(&mut self, _: p::StmtFunctionDef) {}
        fn visit_stmt_async_function_def(&mut self, _: p::StmtAsyncFunctionDef) {}
        fn visit_stmt_class_def(&mut self, _: p::StmtClassDef) {}
    }
    for statement in body {
        Declarations(values).visit_stmt(statement.clone());
    }
}
fn collect_fields(body: &[p::Stmt], values: &mut BTreeMap<String, p::Expr>) {
    struct Fields<'a>(&'a mut BTreeMap<String, p::Expr>);
    impl Visitor for Fields<'_> {
        fn visit_stmt_ann_assign(&mut self, node: p::StmtAnnAssign) {
            let name = match *node.target {
                p::Expr::Name(n) => Some(n.id.to_string()),
                p::Expr::Attribute(a) => Some(a.attr.to_string()),
                _ => None,
            };
            if let Some(name) = name {
                self.0.insert(name, *node.annotation);
            }
        }
    }
    for statement in body {
        Fields(values).visit_stmt(statement.clone());
    }
}
