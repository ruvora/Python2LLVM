//! Static lexical resolution and native shared-cell closure environments.
use super::*;
use rustpython_ast::Visitor;

pub(super) fn lambda_function(node: &p::ExprLambda) -> p::StmtFunctionDef {
    p::StmtFunctionDef {
        range: node.range,
        name: "<lambda>".into(),
        args: node.args.clone(),
        body: vec![p::Stmt::Return(p::StmtReturn {
            range: node.body.range(),
            value: Some(node.body.clone()),
        })],
        decorator_list: vec![],
        returns: None,
        type_comment: None,
        type_params: vec![],
    }
}

#[derive(Default)]
struct Symbols {
    assigned: BTreeSet<String>,
    used: BTreeSet<String>,
    comprehension_used: BTreeSet<String>,
    inline_comprehensions: Vec<p::Expr>,
    globals: BTreeSet<String>,
    nonlocals: BTreeSet<String>,
    declarations: Vec<(u32, String)>,
    annotated: BTreeMap<String, u32>,
    children: Vec<p::StmtFunctionDef>,
    classes: Vec<p::StmtClassDef>,
    class_name: Option<String>,
    function: bool,
    class_body: bool,
    comprehension_owner: Option<comprehensions::BindingOwner>,
    comprehension_targets: BTreeSet<String>,
    walrus_assigned: BTreeSet<String>,
    future_annotations: bool,
    annotation_templates: Arc<crate::compat_parser::TemplatePlans>,
}
impl Symbols {
    fn key(&self, name: &str) -> String {
        Scope {
            class_name: self.class_name.clone(),
            ..Default::default()
        }
        .mangle(name)
    }
    fn declare(&mut self, names: Vec<p::Identifier>, global: bool, offset: u32) {
        for name in names {
            let name = self.key(name.as_str());
            let already = if global {
                self.globals.contains(&name)
            } else {
                self.nonlocals.contains(&name)
            };
            if !already {
                if self.used.contains(&name) {
                    self.declarations.push((
                        offset,
                        format!(
                            "name '{name}' is used prior to {} declaration",
                            if global { "global" } else { "nonlocal" }
                        ),
                    ));
                } else if self.assigned.contains(&name) {
                    self.declarations.push((
                        offset,
                        format!(
                            "name '{name}' is assigned to before {} declaration",
                            if global { "global" } else { "nonlocal" }
                        ),
                    ));
                }
            }
            if global {
                self.globals.insert(name);
            } else {
                self.nonlocals.insert(name);
            }
        }
    }
    fn defaults(&mut self, args: &p::Arguments) {
        for arg in args
            .posonlyargs
            .iter()
            .chain(&args.args)
            .chain(&args.kwonlyargs)
        {
            if let Some(default) = &arg.default {
                self.visit_expr((**default).clone());
            }
        }
    }
    fn comprehension(&mut self, generators: Vec<p::Comprehension>, values: Vec<p::Expr>) {
        let mut child = Symbols {
            class_name: self.class_name.clone(),
            function: self.function,
            class_body: self.class_body,
            comprehension_owner: Some(self.comprehension_owner.unwrap_or(if self.class_body {
                comprehensions::BindingOwner::Class
            } else if self.function {
                comprehensions::BindingOwner::Function
            } else {
                comprehensions::BindingOwner::Module
            })),
            comprehension_targets: self.comprehension_targets.clone(),
            ..Default::default()
        };
        for generator in &generators {
            let mut names = BTreeSet::new();
            control::target_binding_names(&generator.target, &mut names);
            child
                .comprehension_targets
                .extend(names.into_iter().map(|name| self.key(&name)));
        }
        for (index, generator) in generators.into_iter().enumerate() {
            if index == 0 {
                self.visit_expr(generator.iter);
            } else {
                child.visit_expr(generator.iter);
            }
            child.visit_expr(generator.target);
            for filter in generator.ifs {
                child.visit_expr(filter);
            }
        }
        for value in values {
            child.visit_expr(value);
        }
        self.assigned.extend(child.walrus_assigned.iter().cloned());
        self.walrus_assigned
            .extend(child.walrus_assigned.iter().cloned());
        self.declarations.extend(child.declarations);
        // PEP 709 keeps eager comprehensions in the same frame, while their
        // iteration targets are isolated bindings. Inline scope resolution
        // separately propagates nested callable captures without leaking them.
        let used = child
            .used
            .union(&child.comprehension_used)
            .cloned()
            .collect::<BTreeSet<_>>();
        self.comprehension_used
            .extend(used.difference(&child.assigned).cloned());
    }
}
impl Visitor for Symbols {
    walk_match_cases!();
    fn visit_pattern_match_star(&mut self, node: p::PatternMatchStar) {
        if let Some(name) = node.name {
            self.assigned.insert(self.key(name.as_str()));
        }
    }
    fn visit_pattern_match_mapping(&mut self, node: p::PatternMatchMapping) {
        for key in node.keys {
            self.visit_expr(key);
        }
        for pattern in node.patterns {
            self.visit_pattern(pattern);
        }
        if let Some(name) = node.rest {
            self.assigned.insert(self.key(name.as_str()));
        }
    }
    fn visit_pattern_match_as(&mut self, node: p::PatternMatchAs) {
        if let Some(pattern) = node.pattern {
            self.visit_pattern(*pattern);
        }
        if let Some(name) = node.name {
            self.assigned.insert(self.key(name.as_str()));
        }
    }
    fn visit_stmt_async_function_def(&mut self, node: p::StmtAsyncFunctionDef) {
        if !node.type_params.is_empty() {
            for decorator in &node.decorator_list {
                self.visit_expr(decorator.clone());
            }
            self.defaults(&node.args);
            self.assigned.insert(self.key(node.name.as_str()));
            self.children.push(type_parameters::function_factory(
                &asyncs::async_function(&node),
                self.class_name.as_deref(),
                "async",
            ));
            return;
        }
        self.visit_stmt_function_def(asyncs::async_function(&node));
    }
    fn visit_expr_list_comp(&mut self, node: p::ExprListComp) {
        self.inline_comprehensions
            .push(p::Expr::ListComp(node.clone()));
        self.comprehension(node.generators, vec![*node.elt]);
    }
    fn visit_expr_set_comp(&mut self, node: p::ExprSetComp) {
        self.inline_comprehensions
            .push(p::Expr::SetComp(node.clone()));
        self.comprehension(node.generators, vec![*node.elt]);
    }
    fn visit_expr_dict_comp(&mut self, node: p::ExprDictComp) {
        self.inline_comprehensions
            .push(p::Expr::DictComp(node.clone()));
        self.comprehension(node.generators, vec![*node.key, *node.value]);
    }
    fn visit_expr_generator_exp(&mut self, node: p::ExprGeneratorExp) {
        self.comprehension(node.generators.clone(), vec![*node.elt.clone()]);
        self.children.push(generators::generator_function(&node));
    }
    fn visit_expr_named_expr(&mut self, node: p::ExprNamedExpr) {
        let offset = u32::from(node.start());
        self.visit_expr(*node.value);
        if let p::Expr::Name(target) = &*node.target {
            let key = self.key(target.id.as_str());
            if self.comprehension_targets.contains(&key) {
                self.declarations.push((
                    offset,
                    format!(
                        "assignment expression cannot rebind comprehension iteration variable '{}'",
                        target.id
                    ),
                ));
            } else if self.comprehension_owner == Some(comprehensions::BindingOwner::Class) {
                self.declarations.push((
                    offset,
                    "assignment expression within a comprehension cannot be used in a class body"
                        .into(),
                ));
            }
            self.assigned.insert(key.clone());
            self.walrus_assigned.insert(key);
        }
    }
    fn visit_stmt_ann_assign(&mut self, node: p::StmtAnnAssign) {
        if let p::Expr::Name(name) = &*node.target {
            self.annotated
                .insert(self.key(name.id.as_str()), u32::from(node.start()));
        }
        self.visit_expr(*node.target);
        if let Some(value) = node.value {
            self.visit_expr(*value);
        }
    }
    fn visit_keyword(&mut self, node: p::Keyword) {
        self.visit_expr(node.value);
    }
    fn visit_withitem(&mut self, node: p::WithItem) {
        self.visit_expr(node.context_expr);
        if let Some(target) = node.optional_vars {
            self.visit_expr(*target);
        }
    }
    fn visit_expr_name(&mut self, node: p::ExprName) {
        if node.ctx == p::ExprContext::Load {
            self.used.insert(self.key(node.id.as_str()));
        } else {
            self.assigned.insert(self.key(node.id.as_str()));
        }
    }
    fn visit_stmt_function_def(&mut self, node: p::StmtFunctionDef) {
        for decorator in &node.decorator_list {
            self.visit_expr(decorator.clone());
        }
        self.defaults(&node.args);
        self.assigned.insert(self.key(node.name.as_str()));
        if !node.type_params.is_empty() {
            self.children.push(type_parameters::function_factory(
                &node,
                self.class_name.as_deref(),
                suspension_analysis::sync_factory_kind(&node),
            ));
            return;
        }
        if let Some(annotation) = annotations::annotation_function(
            &node,
            self.class_name.as_deref(),
            self.future_annotations,
            &self.annotation_templates,
        ) {
            self.children.push(annotation);
        }
        self.children.push(node);
    }
    fn visit_expr_lambda(&mut self, node: p::ExprLambda) {
        self.defaults(&node.args);
        self.children.push(lambda_function(&node));
    }
    fn visit_stmt_class_def(&mut self, node: p::StmtClassDef) {
        for value in &node.decorator_list {
            self.visit_expr(value.clone());
        }
        self.assigned.insert(self.key(node.name.as_str()));
        if !node.type_params.is_empty() {
            self.children.push(type_parameters::class_factory(&node));
            return;
        }
        for value in &node.bases {
            self.visit_expr(value.clone());
        }
        for keyword in &node.keywords {
            self.visit_expr(keyword.value.clone());
        }
        self.assigned.insert(self.key(node.name.as_str()));
        self.classes.push(node);
    }
    fn visit_stmt_type_alias(&mut self, node: p::StmtTypeAlias) {
        self.assigned
            .insert(self.key(type_parameters::alias_name(&node)));
        self.children.push(if node.type_params.is_empty() {
            type_parameters::alias_evaluator(&node)
        } else {
            type_parameters::alias_factory(&node)
        });
    }
    fn visit_stmt_global(&mut self, node: p::StmtGlobal) {
        let offset = u32::from(node.start());
        self.declare(node.names, true, offset);
    }
    fn visit_stmt_nonlocal(&mut self, node: p::StmtNonlocal) {
        let offset = u32::from(node.start());
        self.declare(node.names, false, offset);
    }
    fn visit_stmt_import(&mut self, node: p::StmtImport) {
        for alias in node.names {
            self.assigned
                .insert(self.key(alias.asname.as_ref().map_or_else(
                    || alias.name.split('.').next().unwrap(),
                    |name| name.as_str(),
                )));
        }
    }
    fn visit_stmt_import_from(&mut self, node: p::StmtImportFrom) {
        for alias in node.names {
            if alias.name.as_str() != "*" {
                self.assigned
                    .insert(self.key(alias.asname.as_ref().unwrap_or(&alias.name).as_str()));
            }
        }
    }
    fn visit_excepthandler_except_handler(&mut self, node: p::ExceptHandlerExceptHandler) {
        if let Some(value) = node.type_ {
            self.visit_expr(*value);
        }
        if let Some(name) = node.name {
            self.assigned.insert(self.key(name.as_str()));
        }
        for statement in node.body {
            self.visit_stmt(statement);
        }
    }
}
fn symbols(body: &[p::Stmt], scope: &Scope) -> Symbols {
    let mut symbols = Symbols {
        class_name: scope.class_name.clone(),
        function: scope.function,
        class_body: scope.class_body,
        comprehension_owner: scope.comprehension_owner,
        future_annotations: scope.future_annotations,
        annotation_templates: scope.annotation_templates.clone(),
        ..Default::default()
    };
    for statement in body {
        symbols.visit_stmt(statement.clone());
    }
    symbols
}
pub(super) fn resolved_class(
    node: &p::StmtClassDef,
    parent: &Scope,
) -> Result<Scope, (u32, String)> {
    let mut scope = Scope {
        class_body: true,
        class_name: Some(node.name.to_string()),
        qualname: parent.qualify(node.name.as_str()),
        annotation_ids: if parent.future_annotations {
            owner_annotations::ids(&node.body)
        } else {
            owner_annotations::class_ids(&node.body)
        },
        future_annotations: parent.future_annotations,
        annotation_templates: parent.annotation_templates.clone(),
        inside_function: parent.function || parent.inside_function,
        type_parameters: parent.type_parameters.clone(),
        ..Default::default()
    };
    let data = symbols(&node.body, &scope);
    if let Some(error) = data.declarations.first() {
        return Err(error.clone());
    }
    scope.globals = data.globals;
    scope.nonlocals = data.nonlocals;
    for name in scope.globals.intersection(&scope.nonlocals) {
        return Err((
            u32::from(node.start()),
            format!("name '{name}' is nonlocal and global"),
        ));
    }
    for (name, offset) in &data.annotated {
        if scope.globals.contains(name) || scope.nonlocals.contains(name) {
            return Err((
                *offset,
                format!(
                    "annotated name '{name}' can't be {}",
                    if scope.globals.contains(name) {
                        "global"
                    } else {
                        "nonlocal"
                    }
                ),
            ));
        }
    }
    let outer = if parent.function || parent.class_body {
        parent.visible.clone()
    } else {
        BTreeSet::new()
    };
    for name in &scope.nonlocals {
        if parent.type_parameters.contains(name) {
            return Err((
                u32::from(node.start()),
                format!("nonlocal binding not allowed for type parameter '{name}'"),
            ));
        }
        if !outer.contains(name) {
            return Err((
                u32::from(node.start()),
                format!("no binding for nonlocal '{name}' found"),
            ));
        }
    }
    scope.locals = data
        .assigned
        .into_iter()
        .filter(|name| !scope.globals.contains(name) && !scope.nonlocals.contains(name))
        .collect();
    // Ordinary class bindings are a namespace, never an enclosing function
    // scope. Methods skip them while retaining the actual outer lexical cells.
    scope.visible = outer.clone();
    scope.visible.insert("__class__".into());
    scope.visible.insert("__classdict__".into());
    scope.visible.insert("__conditional_annotations__".into());
    if !scope.future_annotations
        && (data
            .children
            .iter()
            .any(|child| !matches!(child.name.as_str(), "<lambda>" | "<genexpr>"))
            || !owner_annotations::records(&node.body).is_empty())
    {
        scope.cellvars.insert("__classdict__".into());
    }
    let mut needed = data
        .used
        .into_iter()
        .filter(|name| !scope.locals.contains(name) && !scope.globals.contains(name))
        .collect::<BTreeSet<_>>();
    needed.extend(data.comprehension_used.into_iter().filter(|name| {
        !matches!(
            name.as_str(),
            "__class__" | "__classdict__" | "__conditional_annotations__"
        )
    }));
    needed.extend(scope.nonlocals.iter().cloned());
    let mut children = data.children;
    if let Some(owner) = owner_annotations::owner_function(&node.body, node.range, &scope, true) {
        children.push(owner);
    }
    for child in children {
        let child = resolved(&child, &scope)?;
        for name in child.freevars {
            if matches!(
                name.as_str(),
                "__class__" | "__classdict__" | "__conditional_annotations__"
            ) {
                scope.cellvars.insert(name);
            } else {
                needed.insert(name);
            }
        }
    }
    for expression in &data.inline_comprehensions {
        let child = resolved_comprehension(expression, &scope)?;
        scope.cellvars.extend(child.cellvars);
        for name in child.freevars {
            if matches!(
                name.as_str(),
                "__class__" | "__classdict__" | "__conditional_annotations__"
            ) {
                scope.cellvars.insert(name);
            } else {
                needed.insert(name);
            }
        }
    }
    for child in data.classes {
        let child = resolved_class(&child, &scope)?;
        for name in child.freevars {
            if matches!(
                name.as_str(),
                "__class__" | "__classdict__" | "__conditional_annotations__"
            ) {
                scope.cellvars.insert(name);
            } else {
                needed.insert(name);
            }
        }
    }
    scope.freevars = needed.intersection(&outer).cloned().collect();
    Ok(scope)
}
fn resolved(node: &p::StmtFunctionDef, parent: &Scope) -> Result<Scope, (u32, String)> {
    let mut analysis_parent = parent.clone();
    analysis_parent.comprehension_owner = if node.name.as_str() == "<genexpr>" {
        Some(comprehensions::binding_owner(parent))
    } else {
        None
    };
    analysis_parent.function = true;
    analysis_parent.class_body = false;
    if let Some(owner) = type_parameters::owner(node) {
        analysis_parent.class_name = Some(owner.name.to_string());
    }
    if type_parameters::is_factory(node) {
        let mut names = BTreeSet::new();
        for parameter in &node.type_params {
            let name = analysis_parent.mangle(type_parameters::parameter(parameter).0);
            if !names.insert(name.clone()) {
                return Err((
                    parameter.start().into(),
                    format!("duplicate type parameter '{name}'"),
                ));
            }
        }
    }
    let mut data = symbols(&node.body, &analysis_parent);
    if let Some(error) = data.declarations.first() {
        return Err(error.clone());
    }
    if node.name.as_str() == "<genexpr>" {
        for name in &data.walrus_assigned {
            data.assigned.remove(name);
            if analysis_parent.comprehension_owner == Some(comprehensions::BindingOwner::Module)
                || parent.globals.contains(name)
                || !parent.visible.contains(name)
            {
                data.globals.insert(name.clone());
            } else {
                data.nonlocals.insert(name.clone());
            }
        }
    }
    let mut scope = Scope {
        function: true,
        class_name: analysis_parent.class_name.clone(),
        qualname: parent.qualify(node.name.as_str()),
        globals: data.globals,
        nonlocals: data.nonlocals,
        future_annotations: parent.future_annotations,
        annotation_templates: parent.annotation_templates.clone(),
        inside_function: true,
        comprehension_owner: analysis_parent.comprehension_owner,
        ..Default::default()
    };
    if type_parameters::is_factory(node) {
        scope.qualname = parent.qualname.clone();
        scope.annotation_qualifier = !parent.function || parent.annotation_qualifier;
    }
    let mut params = node
        .args
        .posonlyargs
        .iter()
        .chain(&node.args.args)
        .chain(&node.args.kwonlyargs)
        .map(|arg| analysis_parent.mangle(arg.def.arg.as_str()))
        .chain(
            [&node.args.vararg, &node.args.kwarg]
                .into_iter()
                .flatten()
                .map(|arg| analysis_parent.mangle(arg.arg.as_str())),
        )
        .collect::<BTreeSet<_>>();
    if annotations::is_thunk(node) {
        params.remove("format");
    }
    for name in &params {
        if scope.globals.contains(name) || scope.nonlocals.contains(name) {
            return Err((
                u32::from(node.start()),
                format!(
                    "name '{name}' is parameter and {}",
                    if scope.globals.contains(name) {
                        "global"
                    } else {
                        "nonlocal"
                    }
                ),
            ));
        }
    }
    for name in scope.globals.intersection(&scope.nonlocals) {
        return Err((
            u32::from(node.start()),
            format!("name '{name}' is nonlocal and global"),
        ));
    }
    for (name, offset) in &data.annotated {
        if scope.globals.contains(name) || scope.nonlocals.contains(name) {
            return Err((
                *offset,
                format!(
                    "annotated name '{name}' can't be {}",
                    if scope.globals.contains(name) {
                        "global"
                    } else {
                        "nonlocal"
                    }
                ),
            ));
        }
    }
    let outer = if parent.function || parent.class_body {
        parent.visible.clone()
    } else {
        BTreeSet::new()
    };
    for name in &scope.nonlocals {
        if parent.type_parameters.contains(name) {
            return Err((
                u32::from(node.start()),
                format!("nonlocal binding not allowed for type parameter '{name}'"),
            ));
        }
        if !outer.contains(name) {
            return Err((
                u32::from(node.start()),
                format!("no binding for nonlocal '{name}' found"),
            ));
        }
    }
    let mut assigned = data.assigned;
    let mut raw_bindings = BTreeSet::new();
    local_names(&node.body, &mut raw_bindings);
    assigned.extend(raw_bindings.iter().map(|name| analysis_parent.mangle(name)));
    scope.locals = assigned
        .union(&params)
        .filter(|name| !scope.globals.contains(*name) && !scope.nonlocals.contains(*name))
        .cloned()
        .collect();
    if let Some(owner) = type_parameters::owner(node) {
        scope.locals.remove(&scope.mangle(owner.name.as_str()));
    }
    if let Some(owner) = type_parameters::function_owner(node) {
        scope.locals.remove(&scope.mangle(owner.name.as_str()));
    }
    if let Some(owner) = type_parameters::alias_owner(node) {
        scope
            .locals
            .remove(&scope.mangle(type_parameters::alias_name(owner)));
    }
    scope.type_parameters = parent
        .type_parameters
        .difference(&scope.locals)
        .filter(|name| !scope.globals.contains(*name))
        .cloned()
        .collect();
    if type_parameters::is_factory(node) {
        let parameters = node
            .type_params
            .iter()
            .map(|param| scope.mangle(type_parameters::parameter(param).0))
            .collect::<Vec<_>>();
        scope.type_parameters.extend(parameters);
    }
    scope.visible = outer
        .union(&scope.locals)
        .filter(|name| !scope.globals.contains(*name))
        .cloned()
        .collect();
    let class_annotation = (annotations::is_thunk(node)
        && (parent.class_body || parent.class_annotation)
        && !parent.future_annotations)
        || ((type_parameters::is_factory(node) || type_parameters::is_bound(node))
            && (parent.class_body || parent.class_annotation));
    let mut needed = data.used;
    needed.extend(data.comprehension_used);
    if needed.contains("super") && outer.contains("__class__") {
        needed.insert("__class__".into());
    }
    needed.extend(scope.nonlocals.iter().cloned());
    for child in data.children {
        let child = resolved(&child, &scope)?;
        scope
            .cellvars
            .extend(child.freevars.intersection(&scope.locals).cloned());
        needed.extend(child.freevars);
    }
    for child in data.classes {
        let child = resolved_class(&child, &scope)?;
        scope
            .cellvars
            .extend(child.freevars.intersection(&scope.locals).cloned());
        needed.extend(child.freevars);
    }
    for expression in &data.inline_comprehensions {
        let child = resolved_comprehension(expression, &scope)?;
        scope.cellvars.extend(child.cellvars);
        needed.extend(child.freevars);
    }
    scope.freevars = needed
        .into_iter()
        .filter(|name| {
            !scope.locals.contains(name) && !scope.globals.contains(name) && outer.contains(name)
        })
        .collect();
    if class_annotation {
        scope.class_annotation = true;
        scope.freevars.insert("__classdict__".into());
    }
    if matches!(
        node.type_comment.as_deref(),
        Some(annotations::CLASS_OWNER) | Some(annotations::MODULE_OWNER)
    ) {
        scope.annotation_ids = parent.annotation_ids.clone();
    }
    if node.type_comment.as_deref() == Some(annotations::CLASS_OWNER)
        && !scope.annotation_ids.is_empty()
    {
        scope.freevars.insert("__conditional_annotations__".into());
    }
    scope.frame_slots = Arc::new(
        scope.locals.iter().enumerate()
            .map(|(index, name)| (name.clone(), index as u32))
            .collect(),
    );
    Ok(scope)
}

pub(super) fn resolved_comprehension(
    expression: &p::Expr,
    parent: &Scope,
) -> Result<Scope, (u32, String)> {
    let mut scope = comprehensions::lexical_scope(expression, parent);
    let data = symbols(&comprehensions::inner_body(expression), &scope);
    if let Some(error) = data.declarations.first() {
        return Err(error.clone());
    }
    let mut needed = data.used;
    needed.extend(data.comprehension_used);
    for child in data.children {
        let child = resolved(&child, &scope)?;
        let captured = child
            .freevars
            .iter()
            .filter(|name| {
                scope.locals.contains(*name)
                    || (scope.comprehension_owner == Some(comprehensions::BindingOwner::Class)
                        && name.as_str() == "__class__")
            })
            .cloned()
            .collect::<Vec<_>>();
        scope.cellvars.extend(captured);
        needed.extend(child.freevars);
    }
    for child in data.inline_comprehensions {
        let child = resolved_comprehension(&child, &scope)?;
        scope.cellvars.extend(child.cellvars);
        needed.extend(child.freevars);
    }
    scope.freevars.extend(needed.into_iter().filter(|name| {
        !scope.locals.contains(name)
            && !scope.globals.contains(name)
            && parent.visible.contains(name)
    }));
    Ok(scope)
}

pub(super) fn inlined_cellvars(body: &[p::Stmt], scope: &Scope) -> BTreeSet<String> {
    symbols(body, scope)
        .inline_comprehensions
        .into_iter()
        .flat_map(|expression| {
            resolved_comprehension(&expression, scope)
                .expect("inlined lexical scope was validated")
                .cellvars
        })
        .collect()
}

impl CompatProgram {
    pub(super) fn validate_lexical_scopes(&self) -> Result<(), String> {
        self.validate_lexical_suite(
            &self.body,
            &Scope {
                future_annotations: future_annotations::enabled(&self.body),
                annotation_templates: self.templates.clone(),
                ..Default::default()
            },
        )
    }
    pub(super) fn validate_lexical_suite(
        &self,
        body: &[p::Stmt],
        scope: &Scope,
    ) -> Result<(), String> {
        let data = symbols(body, scope);
        for (name, offset) in &data.annotated {
            if data.globals.contains(name) || data.nonlocals.contains(name) {
                return Err(self.at(
                    *offset,
                    &format!(
                        "annotated name '{name}' can't be {}",
                        if data.globals.contains(name) {
                            "global"
                        } else {
                            "nonlocal"
                        }
                    ),
                ));
            }
        }
        if let Some((offset, message)) = data.declarations.first() {
            return Err(self.at(*offset, message));
        }
        if !scope.function && !scope.class_body && !data.nonlocals.is_empty() {
            return Err(self.at(u32::from(body.first().map_or(p::text_size::TextSize::from(0),Ranged::start)),"nonlocal declaration not allowed at module or class scope without an enclosing function"));
        }
        for child in data.children {
            resolved(&child, scope).map_err(|(offset, message)| self.at(offset, &message))?;
        }
        for expression in &data.inline_comprehensions {
            resolved_comprehension(expression, scope)
                .map_err(|(offset, message)| self.at(offset, &message))?;
        }
        fn classes<'a>(body: &'a [p::Stmt], out: &mut Vec<&'a p::StmtClassDef>) {
            for stmt in body {
                match stmt {
                    p::Stmt::ClassDef(node) => out.push(node),
                    p::Stmt::If(node) => {
                        classes(&node.body, out);
                        classes(&node.orelse, out);
                    }
                    p::Stmt::For(node) => {
                        classes(&node.body, out);
                        classes(&node.orelse, out);
                    }
                    p::Stmt::While(node) => {
                        classes(&node.body, out);
                        classes(&node.orelse, out);
                    }
                    p::Stmt::Try(node) => {
                        classes(&node.body, out);
                        classes(&node.orelse, out);
                        classes(&node.finalbody, out);
                        for handler in &node.handlers {
                            let p::ExceptHandler::ExceptHandler(handler) = handler;
                            classes(&handler.body, out);
                        }
                    }
                    p::Stmt::TryStar(node) => {
                        classes(&node.body, out);
                        classes(&node.orelse, out);
                        classes(&node.finalbody, out);
                        for handler in &node.handlers {
                            let p::ExceptHandler::ExceptHandler(handler) = handler;
                            classes(&handler.body, out);
                        }
                    }
                    p::Stmt::With(node) => classes(&node.body, out),
                    p::Stmt::Match(node) => {
                        for case in &node.cases {
                            classes(&case.body, out);
                        }
                    }
                    _ => {}
                }
            }
        }
        let mut nodes = Vec::new();
        classes(body, &mut nodes);
        for node in nodes {
            if !node.type_params.is_empty() {
                let factory = type_parameters::class_factory(node);
                let generic = resolved(&factory, scope)
                    .map_err(|(offset, message)| self.at(offset, &message))?;
                let inner = type_parameters::owner(&factory).unwrap();
                let class = resolved_class(inner, &generic)
                    .map_err(|(offset, message)| self.at(offset, &message))?;
                self.validate_lexical_suite(&inner.body, &class)?;
                continue;
            }
            let class = resolved_class(node, scope)
                .map_err(|(offset, message)| self.at(offset, &message))?;
            self.validate_lexical_suite(&node.body, &class)?;
        }
        Ok(())
    }
}
impl Generator {
    pub(super) fn resolved_function_scope(
        &self,
        node: &p::StmtFunctionDef,
        parent: &Scope,
    ) -> Scope {
        resolved(node, parent).expect("lexical scopes were validated before code generation")
    }
    pub(super) fn lambda_items(
        &mut self,
        body: &[p::Stmt],
        scope: &Scope,
        items: &mut Vec<Box<r::Item>>,
    ) -> Result<(), String> {
        let data = symbols(body, scope);
        for child in data
            .children
            .into_iter()
            .filter(|node| node.name.as_str() == "<lambda>")
        {
            if !self.emitted_lambdas.insert(u32::from(child.start())) {
                continue;
            }
            items.push(self.function(&child, scope)?);
            if suspension_analysis::sync_factory_kind(&child) == "generator" {
                items.push(self.resumable_body(&child, scope, "generator")?);
            }
            let child_scope = self.function_scope(&child, scope);
            self.definition_items(&child.body, &child_scope, items)?;
        }
        Ok(())
    }
    pub(super) fn closure_creation(
        &mut self,
        node: &p::StmtFunctionDef,
        scope: &Scope,
        statements: &mut Vec<r::Stmt>,
        span: Span,
    ) -> (Box<r::Expr>, Box<r::Expr>) {
        let child = self.function_scope(node, scope);
        self.environment_creation(&child.freevars, scope, statements, span)
    }
    pub(super) fn environment_creation(
        &mut self,
        freevars: &BTreeSet<String>,
        scope: &Scope,
        statements: &mut Vec<r::Stmt>,
        span: Span,
    ) -> (Box<r::Expr>, Box<r::Expr>) {
        if freevars.is_empty() {
            return (
                b::call("Some", vec![b::name("globals", span)], span),
                b::name("None", span),
            );
        }
        let values = freevars
            .iter()
            .map(|name| {
                object(
                    b::try_expr(
                        b::method(
                            b::name("heap", span),
                            if scope.freevars.contains(name)
                                && if scope.class_body {
                                    !scope.cellvars.contains(name)
                                } else {
                                    !scope.locals.contains(name)
                                }
                            {
                                "locals_free_cell"
                            } else {
                                "locals_cell"
                            },
                            vec![
                                b::name("locals", span),
                                b::lit_str(&scope.mangle(name), span),
                            ],
                            span,
                        ),
                        span,
                    ),
                    span,
                )
            })
            .collect();
        let tuple = self.temporary();
        statements.push(b::binding(
            &tuple,
            None,
            Some(b::try_expr(
                b::method(
                    b::name("heap", span),
                    "tuple",
                    vec![vector(values, span)],
                    span,
                ),
                span,
            )),
            span,
        ));
        let environment = b::try_expr(
            b::method(
                b::name("heap", span),
                "closure_environment",
                vec![b::name("globals", span), b::name(&tuple, span)],
                span,
            ),
            span,
        );
        (
            b::call("Some", vec![environment], span),
            b::call("Some", vec![b::name(&tuple, span)], span),
        )
    }
    pub(super) fn lexical_lookup(
        &self,
        name: &str,
        scope: &Scope,
        span: Span,
    ) -> Option<Box<r::Expr>> {
        let mangled = scope.mangle(name);
        if !scope.function
            || (!scope.locals.contains(&mangled) && !scope.freevars.contains(&mangled))
        {
            return None;
        }
        if let Some(index) = scope.local_slot(&mangled) {
            return Some(b::try_expr(
                b::method(
                    b::name("heap", span),
                    "source_load_local_slot",
                    vec![b::name("locals", span), frames::unsigned(index, span)],
                    span,
                ),
                span,
            ));
        }
        Some(b::try_expr(
            b::method(
                b::name("heap", span),
                "source_load_lexical",
                vec![
                    b::name("locals", span),
                    b::lit_str(&mangled, span),
                    b::lit_bool(scope.locals.contains(&mangled), span),
                ],
                span,
            ),
            span,
        ))
    }
}

#[cfg(test)]
mod type_parameter_scope_tests {
    use super::*;
    fn class(source: &str) -> p::StmtClassDef {
        let parsed = crate::compat_codegen::parse(source, "generic_scope.py").unwrap();
        let p::Stmt::ClassDef(node) = &parsed.body[0] else {
            panic!()
        };
        node.clone()
    }
    #[test]
    fn generic_factory_cells_are_transparent_and_class_bindings_do_not_replace_parameter_cells() {
        let original = class("class C[T]:\n    T=42\n    def method(self): return T\n");
        let factory = type_parameters::class_factory(&original);
        let scope = resolved(&factory, &Scope::default()).unwrap();
        assert!(!scope.locals.contains("C"));
        assert!(scope.cellvars.contains("T"));
        assert!(scope.cellvars.contains(".type_params"));
        assert!(scope.type_parameters.contains("T"));
        let inner = type_parameters::owner(&factory).unwrap();
        let class = resolved_class(inner, &scope).unwrap();
        assert_eq!(class.qualname, "C");
        assert!(class.locals.contains("T"));
        assert!(class.freevars.contains("T"));
        let p::Stmt::FunctionDef(method) = &inner.body[2] else {
            panic!()
        };
        let method = resolved(method, &class).unwrap();
        assert!(method.freevars.contains("T"));
        assert_eq!(method.qualname, "C.method");
    }
    #[test]
    fn generic_parameters_use_the_declared_class_private_context() {
        let node = class("class Private[__T]:\n    def method(self):return __T\n");
        let factory = type_parameters::class_factory(&node);
        let scope = resolved(
            &factory,
            &Scope {
                class_name: Some("Outer".into()),
                qualname: "Outer".into(),
                class_body: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(scope.locals.contains("_Private__T"));
        assert!(!scope.locals.contains("_Outer__T"));
        let class = resolved_class(type_parameters::owner(&factory).unwrap(), &scope).unwrap();
        assert_eq!(class.qualname, "Outer.Private");
        assert!(class.freevars.contains("_Private__T"));
    }
    #[test]
    fn nonlocal_type_parameter_is_rejected_but_an_actual_shadowing_function_binding_is_mutable() {
        let error = crate::compat_codegen::parse(
            "class C[T]:\n    def method(self):\n        nonlocal T\n",
            "generic_scope.py",
        )
        .unwrap_err();
        assert!(
            error.contains("nonlocal binding not allowed for type parameter 'T'"),
            "{error}"
        );
        crate::compat_codegen::parse("class C[T]:\n    def method(self):\n        T=1\n        def inner():\n            nonlocal T\n            T=2\n        return inner\n","generic_scope.py").unwrap();
    }
}
