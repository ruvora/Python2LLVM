use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use rustpython_parser::ast;
use rustpython_parser::ast::Ranged;

use crate::classes::{ClassInfo, ExceptionClassInfo, MethodInfo, MethodKind, PropertyInfo, c3_mro};
use crate::types::{DictViewKind, Type};

mod arguments;
mod asyncs;
mod class_redefinitions;
mod decorators;
mod exceptions;
mod functions;
mod generators;
mod imports;
mod reflection;
mod sdk;
mod threads;
pub use functions::NestedFunctionInfo;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OwnershipMarker {
    Shared,
    Transfer,
}

fn ownership_constructor(expression: &ast::Expr) -> bool {
    matches!(expression, ast::Expr::Name(name) if name.id.as_str() == "Annotated")
}

pub(crate) fn ownership_annotation(
    expression: &ast::Expr,
) -> Option<Result<(&ast::Expr, OwnershipMarker), &'static str>> {
    let ast::Expr::Subscript(subscript) = expression else {
        return None;
    };
    if !ownership_constructor(&subscript.value) {
        return None;
    }
    let arguments = match &*subscript.slice {
        ast::Expr::Tuple(arguments) => arguments.elts.as_slice(),
        _ => &[],
    };
    let [
        ty,
        ast::Expr::Constant(ast::ExprConstant {
            value: ast::Constant::Str(marker),
            ..
        }),
    ] = arguments
    else {
        return Some(Err(
            "ownership Annotated requires a type and one string marker",
        ));
    };
    Some(match marker.as_str() {
        "pyrustc:shared" => Ok((ty, OwnershipMarker::Shared)),
        "pyrustc:transfer" => Ok((ty, OwnershipMarker::Transfer)),
        _ => Err("ownership Annotated marker must be \"pyrustc:shared\" or \"pyrustc:transfer\""),
    })
}

pub(crate) fn ownership_marker(annotation: &ast::Expr) -> Option<OwnershipMarker> {
    ownership_annotation(annotation)?
        .ok()
        .map(|(_, marker)| marker)
}

#[derive(Clone, Debug)]
pub struct Signature {
    pub parameters: Vec<(String, Type)>,
    pub return_type: Type,
}

#[derive(Clone, Debug, Default)]
pub struct CallLayout {
    pub positional: Vec<String>,
    pub positional_only: BTreeSet<String>,
    pub keyword_only: BTreeSet<String>,
    pub vararg: Option<String>,
    pub kwarg: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ModuleInitializer {
    pub name: String,
    pub body: ast::Suite,
    pub globals: BTreeSet<String>,
    pub functions: BTreeSet<String>,
    pub classes: BTreeSet<String>,
    pub state: String,
}

#[derive(Debug)]
pub struct Program {
    pub module_initializers: BTreeMap<u32, ModuleInitializer>,
    pub entry_module: Option<u32>,
    pub body: ast::Suite,
    pub functions: BTreeMap<String, Signature>,
    pub globals: BTreeMap<String, Type>,
    pub expression_types: BTreeMap<u32, Type>,
    pub expression_types_by_range: BTreeMap<(u32, u32), Type>,
    pub source: String,
    pub filename: String,
    pub source_map: Option<crate::modules::SourceMap>,
    pub classes: BTreeMap<String, ClassInfo>,
    pub exception_classes: BTreeMap<String, ExceptionClassInfo>,
    pub async_functions: BTreeSet<String>,
    pub generator_functions: BTreeMap<String, (Type, Type, Type)>,
    pub generic_origins: Vec<crate::generics::Origin>,
    pub generic_instances: BTreeMap<String, String>,
    pub sdk: crate::sdk::Registry,
    pub exception_payload_types: BTreeSet<Type>,
    pub exception_argument_types: BTreeSet<Type>,
    pub exception_attribute_types: BTreeMap<String, BTreeSet<Type>>,
    pub call_layouts: BTreeMap<String, CallLayout>,
    pub nested_functions: BTreeMap<u32, NestedFunctionInfo>,
    pub(crate) ownership_transfers: BTreeMap<String, BTreeSet<String>>,
}

impl Program {
    pub fn source_offset(&self, offset: u32) -> u32 {
        crate::generics::source_offset(&self.generic_origins, offset)
    }
    pub fn expression_type(&self, expression: &ast::Expr) -> Option<&Type> {
        self.expression_types_by_range
            .get(&(expression.start().into(), expression.end().into()))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub filename: String,
    pub offset: u32,
    pub line: usize,
    pub column: usize,
    pub message: String,
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            output,
            "{}:{}:{}: {}",
            self.filename, self.line, self.column, self.message
        )
    }
}

impl std::error::Error for Diagnostic {}

#[derive(Clone, Default)]
struct Scope {
    declared: BTreeMap<String, Type>,
    current: BTreeMap<String, Type>,
    initialized: BTreeSet<String>,
    loop_depth: usize,
    function_result: Option<Type>,
    exception_depth: usize,
    current_class: Option<String>,
    initializing_class: Option<String>,
    initialized_fields: BTreeSet<String>,
    receiver_name: Option<String>,
    in_async: bool,
    used_names: BTreeSet<String>,
    generator: Option<(Type, Type, Type)>,
    lexical_types: BTreeMap<String, Type>,
    enclosing_locals: Vec<BTreeMap<String, Type>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Flow {
    Next,
    Return,
    Break,
    Continue,
    Raise,
    Diverge,
}

struct Checker<'a> {
    project_modules: bool,
    super_access_depth: usize,
    source: &'a str,
    filename: &'a str,
    functions: BTreeMap<String, Signature>,
    defaults: BTreeMap<String, BTreeSet<String>>,
    positional_only: BTreeMap<String, BTreeSet<String>>,
    globals: BTreeMap<String, Type>,
    expression_types: BTreeMap<u32, Type>,
    expression_types_by_range: BTreeMap<(u32, u32), Type>,
    diagnostics: Vec<Diagnostic>,
    exception_entries: Vec<Vec<Scope>>,
    cleanup_entries: Vec<CleanupFrame>,
    unreachable_depth: usize,
    classes: BTreeMap<String, ClassInfo>,
    exception_classes: BTreeMap<String, ExceptionClassInfo>,
    annotation_class: Option<String>,
    async_functions: BTreeSet<String>,
    generator_functions: BTreeMap<String, (Type, Type, Type)>,
    generic_origins: Vec<crate::generics::Origin>,
    sdk: crate::sdk::Registry,
    exception_payload_types: BTreeSet<Type>,
    exception_argument_types: BTreeSet<Type>,
    exception_attribute_types: BTreeMap<String, BTreeSet<Type>>,
    call_layouts: BTreeMap<String, CallLayout>,
    nested_functions: BTreeMap<u32, NestedFunctionInfo>,
}

struct CleanupFrame {
    states: Vec<Scope>,
    return_states: Vec<Scope>,
    capture_exceptions: bool,
}

pub fn analyze(source: &str, filename: &str) -> Result<Program, Vec<Diagnostic>> {
    analyze_with_sdk(source, filename, &crate::sdk::Registry::default())
}

pub fn analyze_with_sdk(
    source: &str,
    filename: &str,
    sdk: &crate::sdk::Registry,
) -> Result<Program, Vec<Diagnostic>> {
    let body = crate::parsing::parse_suite(source, filename).map_err(|error| {
        vec![diagnostic(
            source,
            filename,
            error.offset.into(),
            error.to_string(),
        )]
    })?;
    crate::string_literals::validate(&body, source)
        .map_err(|(offset, message)| vec![diagnostic(source, filename, offset, message)])?;
    let repeated_classes = class_redefinitions::validate(&body);
    if !repeated_classes.is_empty() {
        return Err(repeated_classes
            .into_iter()
            .map(|(offset, message)| diagnostic(source, filename, offset, message))
            .collect());
    }
    let expanded = crate::generics::expand(body, source.len() as u32)
        .map_err(|error| vec![diagnostic(source, filename, error.offset, error.message)])?;
    let body = expanded.body;
    let mut checker = Checker {
        project_modules: source.contains("_pyrust_import_module("),
        super_access_depth: 0,
        source,
        filename,
        functions: BTreeMap::new(),
        defaults: BTreeMap::new(),
        positional_only: BTreeMap::new(),
        globals: BTreeMap::new(),
        expression_types: BTreeMap::new(),
        expression_types_by_range: BTreeMap::new(),
        diagnostics: Vec::new(),
        exception_entries: Vec::new(),
        cleanup_entries: Vec::new(),
        unreachable_depth: 0,
        classes: BTreeMap::new(),
        exception_classes: BTreeMap::new(),
        annotation_class: None,
        async_functions: BTreeSet::new(),
        generator_functions: BTreeMap::new(),
        generic_origins: expanded.origins,
        sdk: sdk.clone(),
        exception_payload_types: BTreeSet::new(),
        exception_argument_types: BTreeSet::from([Type::Str]),
        exception_attribute_types: BTreeMap::from([
            ("name".into(), BTreeSet::from([Type::Str])),
            ("msg".into(), BTreeSet::from([Type::Str])),
            ("errno".into(), BTreeSet::from([Type::Int])),
            ("strerror".into(), BTreeSet::from([Type::Str])),
            ("filename".into(), BTreeSet::from([Type::Str])),
            ("filename2".into(), BTreeSet::from([Type::Str])),
            ("winerror".into(), BTreeSet::from([Type::Int])),
            ("characters_written".into(), BTreeSet::from([Type::Int])),
            ("path".into(), BTreeSet::from([Type::Str])),
            ("name_from".into(), BTreeSet::from([Type::Str])),
        ]),
        call_layouts: BTreeMap::new(),
        nested_functions: BTreeMap::new(),
    };
    let mut declarations = Vec::new();
    crate::modules::module_declarations(&body, &mut declarations);
    checker.collect_exception_classes(&declarations);
    checker.collect_classes(&declarations);
    checker.collect_exception_members();
    checker.collect_declarations(&declarations);
    let declaration_errors = checker.diagnostics.len();
    let declaration_types = checker.expression_types.clone();
    let declaration_ranges = checker.expression_types_by_range.clone();
    let mut module_scope;
    let mut passes = 0;
    loop {
        let previous_payloads = checker.exception_payload_types.clone();
        let previous_arguments = checker.exception_argument_types.clone();
        let previous_attributes = checker.exception_attribute_types.clone();
        checker.diagnostics.truncate(declaration_errors);
        checker.expression_types = declaration_types.clone();
        checker.expression_types_by_range = declaration_ranges.clone();
        checker.exception_entries.clear();
        checker.cleanup_entries.clear();
        checker.unreachable_depth = 0;
        module_scope = Scope::default();
        for info in checker.exception_classes.values() {
            module_scope.declared.insert(info.flag.clone(), Type::Bool);
        }
        for (name, ty) in &checker.globals {
            if name.starts_with("_pyrust_exception_field_default_")
                || name.starts_with("_pyrust_exception_method_default_")
            {
                module_scope.declared.insert(name.clone(), ty.clone());
            }
        }
        checker.check_block(&body, &mut module_scope);
        if previous_payloads == checker.exception_payload_types
            && previous_arguments == checker.exception_argument_types
            && previous_attributes == checker.exception_attribute_types
        {
            break;
        }
        passes += 1;
        if passes == 32 {
            checker.diagnostics.push(diagnostic(
                source,
                filename,
                0,
                "exception payload types do not converge to a finite union".into(),
            ));
            break;
        }
    }
    let resolved_methods = checker
        .classes
        .values()
        .flat_map(|class| class.own_methods.values())
        .map(|method| ((method.owner.clone(), method.name.clone()), method.clone()))
        .collect::<BTreeMap<_, _>>();
    for class in checker.classes.values_mut() {
        for method in class.methods.values_mut() {
            if let Some(resolved) =
                resolved_methods.get(&(method.owner.clone(), method.name.clone()))
            {
                *method = resolved.clone();
            }
        }
    }
    if !checker.diagnostics.is_empty() {
        return Err(checker.diagnostics);
    }
    Ok(Program {
        module_initializers: BTreeMap::new(),
        entry_module: None,
        body,
        functions: checker.functions,
        globals: module_scope.declared,
        expression_types: checker.expression_types,
        expression_types_by_range: checker.expression_types_by_range,
        source: source.to_owned(),
        filename: filename.to_owned(),
        source_map: None,
        classes: checker.classes,
        exception_classes: checker.exception_classes,
        async_functions: checker.async_functions,
        generator_functions: checker.generator_functions,
        generic_origins: checker.generic_origins,
        generic_instances: expanded.instances,
        sdk: checker.sdk,
        exception_payload_types: checker.exception_payload_types,
        exception_argument_types: checker.exception_argument_types,
        exception_attribute_types: checker.exception_attribute_types,
        call_layouts: checker.call_layouts,
        nested_functions: checker.nested_functions,
        ownership_transfers: BTreeMap::new(),
    })
}

pub(crate) fn diagnostic(source: &str, filename: &str, offset: u32, message: String) -> Diagnostic {
    let mut end = (offset as usize).min(source.len());
    while !source.is_char_boundary(end) {
        end -= 1;
    }
    let prefix = &source[..end];
    let line = prefix.bytes().filter(|byte| *byte == b'\n').count() + 1;
    let column = prefix.rsplit('\n').next().unwrap_or("").chars().count() + 1;
    Diagnostic {
        filename: filename.to_owned(),
        offset,
        line,
        column,
        message,
    }
}

impl Checker<'_> {
    fn possible_exception(&mut self, scope: &Scope) {
        if self.unreachable_depth > 0 {
            return;
        }
        if let Some(entries) = self.exception_entries.last_mut() {
            entries.push(scope.clone());
        }
        if let Some(entries) = self.cleanup_entries.last_mut() {
            if entries.capture_exceptions {
                entries.states.push(scope.clone());
            }
        }
    }

    fn abrupt_exit(&mut self, scope: &Scope) {
        if self.unreachable_depth > 0 {
            return;
        }
        if let Some(entries) = self.cleanup_entries.last_mut() {
            entries.states.push(scope.clone());
        }
    }

    fn error(&mut self, node: &impl Ranged, message: impl Into<String>) {
        self.diagnostics.push(diagnostic(
            self.source,
            self.filename,
            crate::generics::source_offset(&self.generic_origins, node.start().into()),
            message.into(),
        ));
    }

    fn remember(&mut self, expression: &ast::Expr, ty: Type) -> Type {
        self.expression_types
            .insert(expression.start().into(), ty.clone());
        self.expression_types_by_range.insert(
            (expression.start().into(), expression.end().into()),
            ty.clone(),
        );
        ty
    }

    fn require(&mut self, expression: &ast::Expr, expected: &Type, actual: &Type) {
        if !self.accepts(expected, actual) {
            self.error(expression, format!("expected {expected}, found {actual}"));
        }
    }

    fn accepts(&self, expected: &Type, actual: &Type) -> bool {
        if expected == actual {
            return true;
        }
        match (expected, actual) {
            (Type::Error, Type::ExceptionClass(_)) => true,
            (Type::ExceptionClass(base), Type::ExceptionClass(child)) => self
                .exception_classes
                .get(child)
                .is_some_and(|class| class.mro.contains(base)),
            (Type::Class(base), Type::Class(child)) => self
                .classes
                .get(child)
                .is_some_and(|class| class.mro.contains(base)),
            (Type::ClassObject(base), Type::ClassObject(child)) => self
                .classes
                .get(child)
                .is_some_and(|class| class.mro.contains(base)),
            (Type::Union(expected), Type::Union(actual)) => actual.iter().all(|actual| {
                expected
                    .iter()
                    .any(|expected| self.accepts(expected, actual))
            }),
            (Type::Union(expected), actual) => expected
                .iter()
                .any(|expected| self.accepts(expected, actual)),
            (Type::TupleVar(expected), Type::Tuple(actual)) => {
                actual.iter().all(|item| self.accepts(expected, item))
            }
            (Type::TupleVar(expected), Type::TupleVar(actual)) => self.accepts(expected, actual),
            _ => false,
        }
    }

    fn collect_classes(&mut self, statements: &[ast::Stmt]) {
        for statement in statements {
            let ast::Stmt::ClassDef(class) = statement else {
                continue;
            };
            let name = class.name.to_string();
            if self.exception_classes.contains_key(&name) {
                continue;
            }
            if self.classes.contains_key(&name) {
                self.error(class, format!("class '{name}' is already defined"));
                continue;
            }
            self.classes.insert(
                name.clone(),
                ClassInfo {
                    name,
                    bases: Vec::new(),
                    mro: Vec::new(),
                    fields: BTreeMap::new(),
                    own_fields: BTreeMap::new(),
                    instance_fields: BTreeSet::new(),
                    class_variables: BTreeMap::new(),
                    field_owners: BTreeMap::new(),
                    field_defaults: BTreeMap::new(),
                    field_default_owners: BTreeMap::new(),
                    methods: BTreeMap::new(),
                    own_methods: BTreeMap::new(),
                    properties: BTreeMap::new(),
                    own_properties: BTreeMap::new(),
                    definition: class.clone(),
                },
            );
        }
        let names = self.classes.keys().cloned().collect::<Vec<_>>();
        for name in &names {
            let definition = self.classes[name].definition.clone();
            if !definition.keywords.is_empty()
                || !definition.decorator_list.is_empty()
                || !definition.type_params.is_empty()
            {
                self.error(&definition, "class decorators, metaclass options and generic classes are not implemented yet");
            }
            let mut bases = Vec::new();
            for base in &definition.bases {
                match base {
                    ast::Expr::Name(base) if base.id.as_str() == "object" => {}
                    ast::Expr::Name(base) if self.classes.contains_key(base.id.as_str()) => {
                        bases.push(base.id.to_string())
                    }
                    _ => self.error(base, "base class must be a statically declared class name"),
                }
            }
            self.classes.get_mut(name).unwrap().bases = bases;
            self.annotation_class = Some(name.clone());
            for item in &definition.body {
                let is_async = matches!(item, ast::Stmt::AsyncFunctionDef(_));
                let normalized = match item {
                    ast::Stmt::AsyncFunctionDef(function) => {
                        Some(ast::Stmt::FunctionDef(normalize_async_method(function)))
                    }
                    _ => None,
                };
                let item = normalized.as_ref().unwrap_or(item);
                match item {
                    ast::Stmt::AnnAssign(field) => {
                        if let ast::Expr::Name(field_name) = &*field.target {
                            let ty = self.annotation(&field.annotation);
                            self.remember(&field.target, ty.clone());
                            self.declare_field(
                                name,
                                field_name.id.as_str(),
                                ty.clone(),
                                &field.target,
                                false,
                            );
                            self.classes
                                .get_mut(name)
                                .unwrap()
                                .class_variables
                                .insert(field_name.id.to_string(), ty);
                            if let Some(value) = &field.value {
                                self.classes
                                    .get_mut(name)
                                    .unwrap()
                                    .field_defaults
                                    .insert(field_name.id.to_string(), *value.clone());
                                self.classes
                                    .get_mut(name)
                                    .unwrap()
                                    .field_default_owners
                                    .insert(field_name.id.to_string(), name.clone());
                            }
                        } else {
                            self.error(item, "class field declaration requires a field name");
                        }
                    }
                    ast::Stmt::FunctionDef(method) => {
                        self.collect_class_method(name, method, is_async)
                    }
                    ast::Stmt::Pass(_) => {}
                    ast::Stmt::Expr(value) if matches!(&*value.value, ast::Expr::Constant(value) if matches!(value.value, ast::Constant::Str(_))) =>
                        {}
                    _ => self.error(
                        item,
                        "class body currently supports typed fields and instance methods",
                    ),
                }
            }
            self.annotation_class = None;
        }
        let bases = self
            .classes
            .iter()
            .map(|(name, class)| (name.clone(), class.bases.clone()))
            .collect();
        for name in &names {
            match c3_mro(name, &bases) {
                Ok(mro) => self.classes.get_mut(name).unwrap().mro = mro,
                Err(message) => {
                    let definition = self.classes[name].definition.clone();
                    self.error(&definition, message);
                    self.classes.get_mut(name).unwrap().mro = vec![name.clone()];
                }
            }
        }
        for name in &names {
            let mut fields = BTreeMap::new();
            let mut defaults = BTreeMap::new();
            let mut default_owners = BTreeMap::new();
            let mut field_owners = BTreeMap::new();
            let mut class_variables = BTreeMap::new();
            let mut instance_fields = BTreeSet::new();
            let mut methods = BTreeMap::new();
            let mut properties = BTreeMap::new();
            let mro = self.classes[name].mro.clone();
            for ancestor in mro.iter().rev() {
                let class = self.classes[ancestor].clone();
                for (field, ty) in &class.own_fields {
                    if fields.get(field).is_some_and(|existing| existing != ty) {
                        self.error(
                            &self.classes[name].definition.clone(),
                            format!("inherited field '{field}' has incompatible types"),
                        );
                    }
                    fields.insert(field.clone(), ty.clone());
                    field_owners.insert(field.clone(), ancestor.clone());
                }
                for item in &class.definition.body {
                    if let ast::Stmt::AnnAssign(field) = item {
                        if let ast::Expr::Name(field_name) = &*field.target {
                            if let Some(ty) = class.class_variables.get(field_name.id.as_str()) {
                                class_variables.insert(field_name.id.to_string(), ty.clone());
                            }
                        }
                    }
                }
                instance_fields.extend(class.instance_fields);
                for (field, value) in class.field_defaults {
                    if class.field_default_owners.get(&field) == Some(ancestor) {
                        defaults.insert(field.clone(), value);
                        default_owners.insert(field, ancestor.clone());
                    }
                }
                methods.extend(class.own_methods);
                properties.extend(class.own_properties);
            }
            let class = self.classes.get_mut(name).unwrap();
            class.fields = fields;
            class.field_defaults = defaults;
            class.field_default_owners = default_owners;
            class.field_owners = field_owners;
            class.class_variables = class_variables;
            class.instance_fields = instance_fields;
            class.methods = methods;
            class.properties = properties;
        }
        for name in &names {
            let class = self.classes[name].clone();
            for (property, info) in &class.properties {
                if class.fields.contains_key(property) || class.methods.contains_key(property) {
                    self.error(
                        &info.getter.definition,
                        format!("property '{property}' conflicts with a declared field or method"),
                    );
                }
                if let Some(setter) = &info.setter {
                    if let Some((_, input)) = setter.signature.parameters.get(1) {
                        if !self.accepts(input, &info.getter.signature.return_type) {
                            self.error(
                                &setter.definition,
                                "property setter must accept the getter's declared return type",
                            );
                        }
                    }
                }
            }
            for ancestor in class.mro.iter().skip(1) {
                for (property_name, inherited) in &self.classes[ancestor].own_properties.clone() {
                    let selected = &class.properties[property_name];
                    if !self.compatible_override(&selected.getter, &inherited.getter)
                        || inherited.setter.as_ref().is_some_and(|setter| {
                            selected
                                .setter
                                .as_ref()
                                .is_none_or(|selected| !self.compatible_override(selected, setter))
                        })
                    {
                        self.error(&selected.getter.definition,format!("property '{property_name}' is incompatible with its inherited accessor contract"));
                    }
                }
                for (method_name, inherited) in &self.classes[ancestor].own_methods.clone() {
                    if method_name == "__init__" {
                        continue;
                    }
                    let selected = &class.methods[method_name];
                    if !self.compatible_override(selected, inherited) {
                        self.error(&selected.definition, format!("method '{method_name}' is incompatible with its inherited signature from '{ancestor}'"));
                    }
                }
            }
        }
    }

    fn declare_field(
        &mut self,
        class: &str,
        field: &str,
        ty: Type,
        target: &ast::Expr,
        instance: bool,
    ) {
        if self.classes[class].own_properties.contains_key(field) {
            self.error(
                target,
                format!("field '{field}' conflicts with a declared property"),
            );
        }
        if self.classes[class]
            .own_fields
            .get(field)
            .is_some_and(|existing| existing != &ty)
        {
            self.error(
                target,
                format!("field '{field}' has conflicting type declarations"),
            );
        }
        let info = self.classes.get_mut(class).unwrap();
        info.own_fields.insert(field.to_owned(), ty);
        if instance {
            info.instance_fields.insert(field.to_owned());
        }
    }

    fn compatible_override(&self, selected: &MethodInfo, inherited: &MethodInfo) -> bool {
        let actual = &selected.signature.parameters;
        let expected = &inherited.signature.parameters;
        let skip = usize::from(selected.kind != MethodKind::Static);
        selected.kind == inherited.kind
            && actual.len() == expected.len()
            && actual
                .iter()
                .skip(skip)
                .zip(expected.iter().skip(skip))
                .all(|((actual_name, actual), (expected_name, expected))| {
                    actual_name == expected_name
                        && self.accepts(actual, expected)
                        && (!inherited.defaults.contains_key(expected_name)
                            || selected.defaults.contains_key(actual_name))
                })
            && self.accepts(&method_result(inherited), &method_result(selected))
    }

    fn check_class(&mut self, definition: &ast::StmtClassDef, module_scope: &Scope) {
        let name = definition.name.to_string();
        if self.exception_classes.contains_key(&name) {
            return;
        }
        let Some(class) = self.classes.get(&name).cloned() else {
            return;
        };
        let mut class_scope = module_scope.clone();
        self.annotation_class = Some(name.clone());
        for statement in &definition.body {
            let normalized = match statement {
                ast::Stmt::AsyncFunctionDef(function) => {
                    Some(ast::Stmt::FunctionDef(normalize_async_method(function)))
                }
                _ => None,
            };
            let statement = normalized.as_ref().unwrap_or(statement);
            match statement {
                ast::Stmt::AnnAssign(field) => {
                    if let ast::Expr::Name(field_name) = &*field.target {
                        let Some(ty) = class.own_fields.get(field_name.id.as_str()) else {
                            continue;
                        };
                        if let Some(value) = &field.value {
                            let actual = self.expression(value, &mut class_scope, Some(ty));
                            self.require(value, ty, &actual);
                            class_scope
                                .declared
                                .insert(field_name.id.to_string(), ty.clone());
                            class_scope
                                .current
                                .insert(field_name.id.to_string(), ty.clone());
                            class_scope.initialized.insert(field_name.id.to_string());
                        }
                    }
                }
                ast::Stmt::FunctionDef(function) => {
                    let Some(method) = self.source_method(&name, function) else {
                        continue;
                    };
                    for argument in function
                        .args
                        .posonlyargs
                        .iter()
                        .chain(&function.args.args)
                        .chain(&function.args.kwonlyargs)
                    {
                        if let Some(default) = &argument.default {
                            if let Some((_, expected)) = method
                                .signature
                                .parameters
                                .iter()
                                .find(|(name, _)| name == argument.def.arg.as_str())
                            {
                                let actual =
                                    self.expression(default, &mut class_scope, Some(expected));
                                self.require(default, expected, &actual);
                            }
                        }
                    }
                    let mut method_scope = Scope {
                        declared: self.globals.clone(),
                        current: self.globals.clone(),
                        initialized: self.globals.keys().cloned().collect(),
                        function_result: Some(
                            self.generator_functions
                                .get(&format!("{}::{}", method.owner, method.name))
                                .map(|(_, _, result)| result.clone())
                                .unwrap_or_else(|| method.signature.return_type.clone()),
                        ),
                        generator: self
                            .generator_functions
                            .get(&format!("{}::{}", method.owner, method.name))
                            .cloned(),
                        current_class: Some(name.clone()),
                        in_async: method.is_async,
                        receiver_name: (method.kind != MethodKind::Static)
                            .then(|| {
                                method
                                    .signature
                                    .parameters
                                    .first()
                                    .map(|(name, _)| name.clone())
                            })
                            .flatten(),
                        ..Scope::default()
                    };
                    if function.name.as_str() == "__init__" {
                        method_scope.initializing_class = Some(name.clone());
                        method_scope.initialized_fields =
                            class.field_defaults.keys().cloned().collect();
                    }
                    let mut local_names = BTreeSet::new();
                    collect_local_names(&function.body, &mut local_names);
                    let mut global_names = BTreeSet::new();
                    collect_global_names(&function.body, &mut global_names);
                    local_names.retain(|name| !global_names.contains(name));
                    for name in local_names {
                        method_scope.declared.remove(&name);
                        method_scope.current.remove(&name);
                        method_scope.initialized.remove(&name);
                    }
                    for (parameter, ty) in &method.signature.parameters {
                        if global_names.contains(parameter) {
                            self.error(
                                function,
                                format!("parameter '{parameter}' cannot also be global"),
                            );
                        }
                        method_scope.declared.insert(parameter.clone(), ty.clone());
                        method_scope.current.insert(parameter.clone(), ty.clone());
                        method_scope.initialized.insert(parameter.clone());
                    }
                    self.prepare_nested_scope(function, &mut method_scope);
                    let flow = self.check_block(&function.body, &mut method_scope);
                    if method_scope.function_result.as_ref() != Some(&Type::None)
                        && !matches!(flow, Flow::Return | Flow::Raise | Flow::Diverge)
                    {
                        self.error(
                            function,
                            format!(
                                "method '{}' may finish without returning {}",
                                function.name, method.signature.return_type
                            ),
                        );
                    }
                    if flow == Flow::Next {
                        self.require_initialized_fields(&method_scope, function);
                    }
                    if function.name.as_str() == "__init__" {
                        if let Some(info) = self
                            .classes
                            .get_mut(&name)
                            .and_then(|class| class.own_methods.get_mut("__init__"))
                        {
                            info.initialized_fields = method_scope.initialized_fields.clone();
                        }
                    }
                }
                _ => {}
            }
        }
        if !class.own_methods.contains_key("__init__") {
            let inherited_fields = class
                .methods
                .get("__init__")
                .and_then(|method| self.classes.get(&method.owner))
                .map(|owner| owner.fields.keys().cloned().collect::<BTreeSet<_>>())
                .unwrap_or_default();
            let missing = class
                .fields
                .keys()
                .filter(|field| {
                    !class.field_defaults.contains_key(*field) && !inherited_fields.contains(*field)
                })
                .cloned()
                .collect::<Vec<_>>();
            if !missing.is_empty() {
                self.error(
                    definition,
                    format!(
                        "class '{name}' has fields without an initializer: {}",
                        missing.join(", ")
                    ),
                );
            }
        }
        self.annotation_class = None;
    }

    fn require_initialized_fields(&mut self, scope: &Scope, node: &impl Ranged) {
        let Some(name) = &scope.initializing_class else {
            return;
        };
        let fields = if let Some(info) = self.exception_classes.get(name) {
            &info.fields
        } else {
            &self.classes[name].fields
        };
        let missing = fields
            .keys()
            .filter(|field| !scope.initialized_fields.contains(*field))
            .cloned()
            .collect::<Vec<_>>();
        if !missing.is_empty() {
            self.error(
                node,
                format!(
                    "initializer does not initialize fields: {}",
                    missing.join(", ")
                ),
            );
        }
    }

    fn collect_declarations(&mut self, statements: &[ast::Stmt]) {
        for statement in statements {
            match statement {
                ast::Stmt::AsyncFunctionDef(function) => self.register_async(function),
                ast::Stmt::FunctionDef(function) => {
                    let name = function.name.to_string();
                    let signature = self.function_signature(function);
                    self.register_generator(function, &signature);
                    if self.functions.insert(name.clone(), signature).is_some() {
                        self.error(statement, format!("function '{name}' is already defined"));
                    }
                }
                ast::Stmt::AnnAssign(assignment) => {
                    if let ast::Expr::Name(name) = &*assignment.target {
                        let ty = self.annotation(&assignment.annotation);
                        let name = name.id.to_string();
                        if self.globals.insert(name.clone(), ty).is_some() {
                            self.error(statement, format!("variable '{name}' is already declared"));
                        }
                    }
                }
                _ => {}
            }
        }
        for name in self.functions.keys().cloned().collect::<Vec<_>>() {
            if self.globals.contains_key(&name) {
                self.diagnostics.push(diagnostic(
                    self.source,
                    self.filename,
                    0,
                    format!("'{name}' is used for both a function and a variable"),
                ));
            }
        }
    }

    fn function_signature(&mut self, function: &ast::StmtFunctionDef) -> Signature {
        let mut parameters = Vec::new();
        let mut defaults = BTreeSet::new();
        let mut names = BTreeSet::new();
        let positional_only = function
            .args
            .posonlyargs
            .iter()
            .map(|argument| argument.def.arg.to_string())
            .collect();
        let mut layout = CallLayout {
            positional: function
                .args
                .posonlyargs
                .iter()
                .chain(&function.args.args)
                .map(|argument| argument.def.arg.to_string())
                .collect(),
            positional_only: function
                .args
                .posonlyargs
                .iter()
                .map(|argument| argument.def.arg.to_string())
                .collect(),
            keyword_only: function
                .args
                .kwonlyargs
                .iter()
                .map(|argument| argument.def.arg.to_string())
                .collect(),
            vararg: function
                .args
                .vararg
                .as_ref()
                .map(|argument| argument.arg.to_string()),
            kwarg: function
                .args
                .kwarg
                .as_ref()
                .map(|argument| argument.arg.to_string()),
        };
        for argument in function
            .args
            .posonlyargs
            .iter()
            .chain(&function.args.args)
            .chain(&function.args.kwonlyargs)
        {
            let name = argument.def.arg.to_string();
            let ty = match &argument.def.annotation {
                Some(annotation) => self.annotation(annotation),
                None => {
                    self.error(
                        &argument.def,
                        format!("parameter '{name}' requires a type annotation"),
                    );
                    Type::None
                }
            };
            if !names.insert(name.clone()) {
                self.error(&argument.def, format!("duplicate parameter '{name}'"));
            }
            if argument.default.is_some() {
                defaults.insert(name.clone());
            }
            parameters.push((name, ty));
        }
        for (argument, variadic) in [(&function.args.vararg, true), (&function.args.kwarg, false)] {
            if let Some(argument) = argument {
                let element = argument
                    .annotation
                    .as_deref()
                    .map(|annotation| self.annotation(annotation))
                    .unwrap_or_else(|| {
                        self.error(
                            argument.as_ref(),
                            format!("parameter '{}' requires a type annotation", argument.arg),
                        );
                        Type::None
                    });
                let ty = if variadic {
                    Type::TupleVar(Box::new(element))
                } else {
                    Type::Dict(Box::new(Type::Str), Box::new(element))
                };
                if !names.insert(argument.arg.to_string()) {
                    self.error(
                        argument.as_ref(),
                        format!("duplicate parameter '{}'", argument.arg),
                    );
                }
                parameters.push((argument.arg.to_string(), ty));
                defaults.insert(argument.arg.to_string());
            }
        }
        if parameters.len() > 12 {
            self.error(function,"native function signatures support at most 12 parameter slots, including receivers and variadic containers; combine arguments in tuple[T, ...]");
        }
        self.call_layouts
            .insert(function.name.to_string(), std::mem::take(&mut layout));
        if !function.type_params.is_empty() {
            self.error(function, "generic function lowering is not implemented");
        }
        if !function.decorator_list.is_empty() {
            self.error(function, "function decorators are not implemented");
        }
        let return_type = match &function.returns {
            Some(annotation) => self.annotation(annotation),
            None => {
                self.error(function, "function requires a return type annotation");
                Type::None
            }
        };
        self.defaults.insert(function.name.to_string(), defaults);
        self.positional_only
            .insert(function.name.to_string(), positional_only);
        Signature {
            parameters,
            return_type,
        }
    }

    fn annotation(&mut self, expression: &ast::Expr) -> Type {
        let Some(ownership) = ownership_annotation(expression) else {
            return self.plain_annotation(expression);
        };
        let ty = match ownership {
            Ok((ty, _)) => self.plain_annotation(ty),
            Err(message) => {
                self.error(expression, message);
                Type::None
            }
        };
        self.remember(expression, ty)
    }

    fn plain_annotation(&mut self, expression: &ast::Expr) -> Type {
        let ty = match expression {
            ast::Expr::Name(name) => match name.id.as_str() {
                "int" => Type::Int,
                "float" => Type::Float,
                "bool" => Type::Bool,
                "str" => Type::Str,
                "bytes" => Type::Bytes,
                "None" => Type::None,
                "range" => Type::Range,
                "_pyrust_ModuleEpoch" => Type::ModuleEpoch,
                "TracebackType" | "_pyrust_types_TracebackType" => Type::Traceback,
                "Self" if self.annotation_class.is_some() => {
                    let name = self.annotation_class.clone().unwrap();
                    if self.exception_classes.contains_key(&name) {
                        Type::ExceptionClass(name)
                    } else {
                        Type::Class(name)
                    }
                }
                name if self.exception_classes.contains_key(name) => {
                    Type::ExceptionClass(name.to_owned())
                }
                name if self.classes.contains_key(name) => Type::Class(name.to_owned()),
                name if self.sdk.type_for_symbol(name).is_some() => {
                    self.sdk.type_for_symbol(name).unwrap().ty()
                }
                name if self.is_exception_type(name) => Type::Error,
                "Any" | "object" => {
                    self.error(expression, "a concrete type or finite union is required");
                    Type::None
                }
                _ => {
                    self.error(expression, format!("unknown type '{}'", name.id));
                    Type::None
                }
            },
            ast::Expr::Constant(value) if matches!(value.value, ast::Constant::None) => Type::None,
            ast::Expr::Constant(value) => {
                if let ast::Constant::Str(annotation) = &value.value {
                    match crate::parsing::parse_expression(annotation, self.filename) {
                        Ok(parsed) => {
                            let offsets = std::mem::take(&mut self.expression_types);
                            let ranges = std::mem::take(&mut self.expression_types_by_range);
                            let previous_errors = self.diagnostics.len();
                            let result = self.plain_annotation(&parsed);
                            self.expression_types = offsets;
                            self.expression_types_by_range = ranges;
                            for error in &mut self.diagnostics[previous_errors..] {
                                *error = diagnostic(
                                    self.source,
                                    self.filename,
                                    expression.start().into(),
                                    error.message.clone(),
                                );
                            }
                            result
                        }
                        Err(error) => {
                            self.error(
                                expression,
                                format!("invalid forward type annotation: {error}"),
                            );
                            Type::None
                        }
                    }
                } else {
                    self.error(expression, "invalid type annotation");
                    Type::None
                }
            }
            ast::Expr::BinOp(operation) if operation.op == ast::Operator::BitOr => {
                let left = self.plain_annotation(&operation.left);
                let right = self.plain_annotation(&operation.right);
                Type::union([left, right])
            }
            ast::Expr::Subscript(subscript) if ownership_constructor(&subscript.value) => {
                self.error(
                    expression,
                    "ownership Annotated must wrap the whole declaration type",
                );
                Type::None
            }
            ast::Expr::Subscript(subscript) => {
                let constructor = match &*subscript.value {
                    ast::Expr::Name(name) => name.id.as_str(),
                    _ => "",
                };
                let constructor = constructor
                    .strip_prefix("_pyrust_asyncio_")
                    .unwrap_or(constructor);
                let constructor = constructor
                    .strip_prefix("_pyrust_concurrent_")
                    .unwrap_or(constructor);
                let arguments = match &*subscript.slice {
                    ast::Expr::Tuple(items) => items.elts.iter().collect::<Vec<_>>(),
                    item => vec![item],
                };
                match (constructor, arguments.as_slice()) {
                    ("Coroutine" | "Awaitable", [result]) => {
                        Type::Coroutine(Box::new(self.plain_annotation(result)))
                    }
                    ("Coroutine", [yielded, sent, result]) => {
                        self.plain_annotation(yielded);
                        self.plain_annotation(sent);
                        Type::Coroutine(Box::new(self.plain_annotation(result)))
                    }
                    ("Task", [result]) => Type::Task(Box::new(self.plain_annotation(result))),
                    ("Generator", [yielded, sent, result]) => Type::Generator(
                        Box::new(self.plain_annotation(yielded)),
                        Box::new(self.plain_annotation(sent)),
                        Box::new(self.plain_annotation(result)),
                    ),
                    ("Iterator" | "Iterable", [yielded]) => Type::Generator(
                        Box::new(self.plain_annotation(yielded)),
                        Box::new(Type::None),
                        Box::new(Type::None),
                    ),
                    ("Thread", [result]) => Type::Thread(Box::new(self.plain_annotation(result))),
                    ("Queue", [item]) => Type::Queue(Box::new(self.plain_annotation(item))),
                    ("type", [item]) => match self.plain_annotation(item) {
                        Type::Class(name) => Type::ClassObject(name),
                        Type::Error | Type::ExceptionClass(_) => Type::ErrorType,
                        _ => {
                            self.error(expression, "type[...] requires a declared class");
                            Type::None
                        }
                    },
                    ("KeysView", [item]) => {
                        Type::DictView(DictViewKind::Keys, Box::new(self.plain_annotation(item)))
                    }
                    ("ValuesView", [item]) => {
                        Type::DictView(DictViewKind::Values, Box::new(self.plain_annotation(item)))
                    }
                    ("ItemsView", [key, value]) => Type::DictView(
                        DictViewKind::Items,
                        Box::new(Type::Tuple(vec![
                            self.plain_annotation(key),
                            self.plain_annotation(value),
                        ])),
                    ),
                    ("list", [item]) => Type::List(Box::new(self.plain_annotation(item))),
                    ("set", [item]) => Type::Set(Box::new(self.plain_annotation(item))),
                    ("dict", [key, value]) => {
                        let key = self.plain_annotation(key);
                        if !key.is_hashable() {
                            self.error(
                                expression,
                                format!("dictionary key type {key} is not hashable"),
                            );
                        }
                        Type::Dict(Box::new(key), Box::new(self.plain_annotation(value)))
                    }
                    ("tuple", [item, ellipsis]) if matches!(ellipsis, ast::Expr::Constant(c) if c.value == ast::Constant::Ellipsis) => {
                        Type::TupleVar(Box::new(self.plain_annotation(item)))
                    }
                    ("tuple", items) => {
                        if items.len() > 12 {
                            self.error(expression,"fixed tuples support at most 12 elements; use tuple[T, ...] for longer tuples");
                        }
                        Type::Tuple(items.iter().map(|item| self.plain_annotation(item)).collect())
                    }
                    ("Optional", [item]) => {
                        Type::union([self.plain_annotation(item), Type::None])
                    }
                    ("Union", items) if !items.is_empty() => Type::union(
                        items
                            .iter()
                            .map(|item| self.plain_annotation(item))
                            .collect::<Vec<_>>(),
                    ),
                    ("Callable", [parameters, result]) => {
                        let parameters = match parameters {
                            ast::Expr::List(parameters) => parameters
                                .elts
                                .iter()
                                .map(|item| self.plain_annotation(item))
                                .collect(),
                            _ => {
                                self.error(
                                    expression,
                                    "Callable parameters must be an explicit type list",
                                );
                                Vec::new()
                            }
                        };
                        if parameters.len() > 12 {
                            self.error(expression,"Callable signatures support at most 12 parameter slots; combine arguments in tuple[T, ...]");
                        }
                        Type::Function(parameters, Box::new(self.plain_annotation(result)))
                    }
                    _ => {
                        self.error(expression, "invalid or unsupported type annotation");
                        Type::None
                    }
                }
            }
            _ => {
                self.error(expression, "invalid or unsupported type annotation");
                Type::None
            }
        };
        self.remember(expression, ty)
    }

    fn check_block(&mut self, statements: &[ast::Stmt], scope: &mut Scope) -> Flow {
        let mut flow = Flow::Next;
        let mut unreachable_scope = None;
        for statement in statements {
            if self.project_modules
                && matches!(statement,ast::Stmt::Expr(node) if matches!(&*node.value,ast::Expr::Call(call) if matches!(&*call.func,ast::Expr::Name(name) if name.id.as_str()=="_pyrust_module_boundary")))
            {
                if let Some(unreachable) = unreachable_scope.take() {
                    let unreachable: Scope = unreachable;
                    for (name, ty) in unreachable.declared {
                        scope.declared.entry(name).or_insert(ty);
                    }
                }
                flow = Flow::Next;
            }
            if flow != Flow::Next {
                let unreachable = unreachable_scope.get_or_insert_with(|| scope.clone());
                self.unreachable_depth += 1;
                self.check_statement(statement, unreachable);
                self.unreachable_depth -= 1;
            } else {
                flow = self.check_statement(statement, scope);
            }
        }
        if let Some(unreachable) = unreachable_scope {
            for (name, ty) in unreachable.declared {
                scope.declared.entry(name).or_insert(ty);
            }
        }
        flow
    }

    fn check_statement(&mut self, statement: &ast::Stmt, scope: &mut Scope) -> Flow {
        match statement {
            ast::Stmt::AsyncFunctionDef(function) => {
                return self.check_async_function(function, scope);
            }
            ast::Stmt::FunctionDef(function) => {
                if scope.function_result.is_some() {
                    return self.check_nested_function(function, scope);
                }
                let Some(signature) = self.functions.get(function.name.as_str()).cloned() else {
                    return Flow::Next;
                };
                for argument in function
                    .args
                    .posonlyargs
                    .iter()
                    .chain(&function.args.args)
                    .chain(&function.args.kwonlyargs)
                {
                    if let Some(default) = &argument.default {
                        let ty = &signature
                            .parameters
                            .iter()
                            .find(|(name, _)| name == argument.def.arg.as_str())
                            .unwrap()
                            .1;
                        let actual = self.expression(default, scope, Some(ty));
                        self.require(default, ty, &actual);
                    }
                }
                let mut function_scope = Scope {
                    declared: self.globals.clone(),
                    current: self.globals.clone(),
                    initialized: self.globals.keys().cloned().collect(),
                    function_result: Some(
                        self.generator_functions
                            .get(function.name.as_str())
                            .map(|(_, _, result)| result.clone())
                            .unwrap_or_else(|| signature.return_type.clone()),
                    ),
                    generator: self
                        .generator_functions
                        .get(function.name.as_str())
                        .cloned(),
                    in_async: self.async_functions.contains(function.name.as_str()),
                    ..Scope::default()
                };
                let mut local_names = BTreeSet::new();
                collect_local_names(&function.body, &mut local_names);
                let mut global_names = BTreeSet::new();
                collect_global_names(&function.body, &mut global_names);
                local_names.retain(|name| !global_names.contains(name));
                for name in local_names {
                    function_scope.declared.remove(&name);
                    function_scope.current.remove(&name);
                    function_scope.initialized.remove(&name);
                }
                for (name, ty) in &signature.parameters {
                    if global_names.contains(name) {
                        self.error(
                            function,
                            format!("parameter '{name}' cannot also be global"),
                        );
                    }
                    function_scope.declared.insert(name.clone(), ty.clone());
                    function_scope.current.insert(name.clone(), ty.clone());
                    function_scope.initialized.insert(name.clone());
                }
                self.prepare_nested_scope(function, &mut function_scope);
                let flow = self.check_block(&function.body, &mut function_scope);
                if function_scope.function_result.as_ref() != Some(&Type::None)
                    && !matches!(flow, Flow::Return | Flow::Raise | Flow::Diverge)
                {
                    self.error(
                        statement,
                        format!(
                            "function '{}' may finish without returning {}",
                            function.name, signature.return_type
                        ),
                    );
                }
            }
            ast::Stmt::ClassDef(class) => {
                if scope.function_result.is_some() {
                    self.error(class, "nested class definitions are not implemented yet");
                    return Flow::Next;
                }
                if self.exception_classes.contains_key(class.name.as_str()) {
                    self.check_exception_class(class, scope);
                } else {
                    self.check_class(class, scope);
                }
            }
            ast::Stmt::AnnAssign(assignment) => {
                let expected = self.annotation(&assignment.annotation);
                if let ast::Expr::Attribute(_) = &*assignment.target {
                    if let Some(declared) = self.target_type(&assignment.target, scope) {
                        if declared != expected {
                            self.error(
                                &*assignment.target,
                                format!("field annotation requires {declared}, found {expected}"),
                            );
                        }
                        self.remember(&assignment.target, declared.clone());
                        if let Some(value) = &assignment.value {
                            let actual = self.expression(value, scope, Some(&declared));
                            self.assign(&assignment.target, &actual, scope);
                        }
                    }
                    return Flow::Next;
                }
                let ast::Expr::Name(name) = &*assignment.target else {
                    self.error(
                        &*assignment.target,
                        "typed declarations currently require a variable name",
                    );
                    return Flow::Next;
                };
                let name = name.id.to_string();
                if scope.declared.contains_key(&name) {
                    self.error(
                        &*assignment.target,
                        format!("variable '{name}' is already declared"),
                    );
                }
                scope.declared.insert(name.clone(), expected.clone());
                scope.current.insert(name.clone(), expected.clone());
                self.remember(&assignment.target, expected.clone());
                if let Some(value) = &assignment.value {
                    let actual = self.expression(value, scope, Some(&expected));
                    self.require(value, &expected, &actual);
                    scope.initialized.insert(name);
                }
            }
            ast::Stmt::Assign(assignment) => {
                if self.exception_assignment_statement(assignment, scope) {
                    return Flow::Next;
                }
                let context = assignment
                    .targets
                    .first()
                    .and_then(|target| self.target_type(target, scope));
                let actual = self.expression(&assignment.value, scope, context.as_ref());
                for target in &assignment.targets {
                    self.assign(target, &actual, scope);
                }
            }
            ast::Stmt::AugAssign(assignment) => {
                let left = self.expression(&assignment.target, scope, None);
                let right = self.expression(&assignment.value, scope, None);
                let actual = self.binary_type(
                    &assignment.target,
                    &left,
                    &assignment.op,
                    &right,
                    &assignment.value,
                );
                self.assign(&assignment.target, &actual, scope);
            }
            ast::Stmt::Return(returned) => {
                let Some(expected) = scope.function_result.clone() else {
                    self.error(statement, "return is only valid inside a function");
                    return Flow::Return;
                };
                let actual = returned
                    .value
                    .as_ref()
                    .map(|value| self.expression(value, scope, Some(&expected)))
                    .unwrap_or(Type::None);
                if !self.accepts(&expected, &actual) {
                    self.error(
                        statement,
                        format!("return requires {expected}, found {actual}"),
                    );
                }
                if let Some(frame) = self.cleanup_entries.last_mut() {
                    frame.return_states.push(scope.clone());
                } else {
                    self.require_initialized_fields(scope, statement);
                }
                self.abrupt_exit(scope);
                return Flow::Return;
            }
            ast::Stmt::If(conditional) => {
                self.expression(&conditional.test, scope, None);
                let mut then_scope = scope.clone();
                let mut else_scope = scope.clone();
                self.narrow_condition(&conditional.test, &mut then_scope, &mut else_scope);
                let then_flow = self.check_block(&conditional.body, &mut then_scope);
                let else_flow = self.check_block(&conditional.orelse, &mut else_scope);
                self.merge_branches(scope, &then_scope, &else_scope, then_flow, else_flow);
                if then_flow == else_flow {
                    return then_flow;
                }
                if then_flow != Flow::Next && else_flow != Flow::Next {
                    return Flow::Diverge;
                }
            }
            ast::Stmt::While(repeated) => {
                self.expression(&repeated.test, scope, None);
                let mut body_scope = scope.clone();
                let mut exit_scope = scope.clone();
                self.narrow_condition(&repeated.test, &mut body_scope, &mut exit_scope);
                body_scope.loop_depth += 1;
                self.check_block(&repeated.body, &mut body_scope);
                self.merge_declarations(scope, &body_scope);
                let mut else_scope = scope.clone();
                self.check_block(&repeated.orelse, &mut else_scope);
                self.merge_declarations(scope, &else_scope);
                scope.current = scope.declared.clone();
            }
            ast::Stmt::For(repeated) => {
                let iterable = self.expression(&repeated.iter, scope, None);
                let element = iterable.iterable_element().or_else(|| {
                    if matches!(&iterable, Type::Tuple(items) if items.is_empty()) {
                        self.target_type(&repeated.target, scope)
                    } else {
                        None
                    }
                });
                let mut body_scope = scope.clone();
                body_scope.loop_depth += 1;
                if let Some(element) = element {
                    self.assign(&repeated.target, &element, &mut body_scope);
                } else {
                    self.error(&*repeated.iter, format!("{iterable} cannot be iterated"));
                }
                self.check_block(&repeated.body, &mut body_scope);
                self.merge_declarations(scope, &body_scope);
                let mut else_scope = scope.clone();
                self.check_block(&repeated.orelse, &mut else_scope);
                self.merge_declarations(scope, &else_scope);
                scope.current = scope.declared.clone();
            }
            ast::Stmt::AsyncFor(repeated) => return self.check_async_for(repeated, scope),
            ast::Stmt::Expr(expression) => {
                self.expression(&expression.value, scope, None);
            }
            ast::Stmt::Assert(assertion) => {
                self.expression(&assertion.test, scope, None);
                if let Some(message) = &assertion.msg {
                    self.expression(message, scope, None);
                }
                self.possible_exception(scope);
            }
            ast::Stmt::Raise(raised) => {
                if let Some(exception) = &raised.exc {
                    let actual = if matches!(&**exception, ast::Expr::Name(name) if self.is_exception_type(name.id.as_str()))
                    {
                        self.remember(exception, Type::Error)
                    } else {
                        self.expression(exception, scope, Some(&Type::Error))
                    };
                    self.require(exception, &Type::Error, &actual);
                }
                if let Some(cause) = &raised.cause {
                    let actual = if matches!(&**cause,ast::Expr::Name(name) if self.is_exception_type(name.id.as_str()))
                    {
                        self.remember(cause, Type::Error)
                    } else {
                        self.expression(cause, scope, None)
                    };
                    if !Type::union([Type::Error, Type::None]).accepts(&actual) {
                        self.error(&**cause, "exception cause must be an exception or None");
                    }
                }
                self.possible_exception(scope);
                return Flow::Raise;
            }
            ast::Stmt::Try(attempt) => {
                return self.check_try(attempt, scope);
            }
            ast::Stmt::With(context) => {
                return self.check_with(&context.items, &context.body, scope, false);
            }
            ast::Stmt::AsyncWith(context) => {
                return self.check_with(&context.items, &context.body, scope, true);
            }
            ast::Stmt::Break(_) => {
                if scope.loop_depth == 0 {
                    self.error(statement, "break is only valid inside a loop");
                }
                self.abrupt_exit(scope);
                return Flow::Break;
            }
            ast::Stmt::Continue(_) => {
                if scope.loop_depth == 0 {
                    self.error(statement, "continue is only valid inside a loop");
                }
                self.abrupt_exit(scope);
                return Flow::Continue;
            }
            ast::Stmt::Pass(_) => {}
            ast::Stmt::Nonlocal(declaration) => {
                if scope.function_result.is_none() {
                    self.error(
                        declaration,
                        "nonlocal is only valid inside a nested function",
                    );
                }
            }
            ast::Stmt::Global(declaration) => {
                if scope.function_result.is_some() {
                    for name in &declaration.names {
                        if scope.used_names.contains(name.as_str()) {
                            self.error(
                                declaration,
                                format!("global '{name}' is used before its global declaration"),
                            );
                        }
                        if let Some(ty) = self.globals.get(name.as_str()).cloned() {
                            scope.declared.insert(name.to_string(), ty.clone());
                            scope.current.insert(name.to_string(), ty);
                            scope.initialized.insert(name.to_string());
                        } else {
                            self.error(
                                declaration,
                                format!("global '{name}' requires a module-level type declaration"),
                            );
                        }
                    }
                }
            }
            ast::Stmt::ImportFrom(import)
                if import.module.as_ref().is_some_and(|module| {
                    module.as_str() == "typing" || module.as_str() == "collections.abc"
                }) =>
            {
                for alias in &import.names {
                    let supported = match alias.name.as_str() {
                        "Annotated" => import.module.as_deref() == Some("typing"),
                        "Callable"
                            | "Optional"
                            | "Union"
                            | "Coroutine"
                            | "Awaitable"
                            | "Generator"
                            | "Iterator"
                            | "Iterable"
                            | "KeysView"
                            | "ValuesView"
                            | "ItemsView"
                            | "Self" => true,
                        _ => false,
                    };
                    if !supported || alias.asname.is_some() {
                        self.error(statement, "this typing import or alias is not supported by the declared static type interface");
                    }
                }
            }
            _ => self.error(
                statement,
                "this statement is not implemented by the native compiler yet",
            ),
        }
        Flow::Next
    }

    fn merge_declarations(&mut self, destination: &mut Scope, source: &Scope) {
        for (name, ty) in &source.declared {
            if let Some(existing) = destination.declared.get(name) {
                if existing != ty {
                    self.diagnostics.push(diagnostic(
                        self.source,
                        self.filename,
                        0,
                        format!(
                            "variable '{name}' has incompatible declarations {existing} and {ty}"
                        ),
                    ));
                }
            } else {
                destination.declared.insert(name.clone(), ty.clone());
            }
        }
    }

    fn intersect_scopes(&mut self, baseline: &Scope, states: &[Scope]) -> Scope {
        let mut result = baseline.clone();
        if let Some(first) = states.first() {
            result.initialized = first.initialized.clone();
            result.initialized_fields = first.initialized_fields.clone();
            for state in states.iter().skip(1) {
                result.initialized = result
                    .initialized
                    .intersection(&state.initialized)
                    .cloned()
                    .collect();
                result.initialized_fields = result
                    .initialized_fields
                    .intersection(&state.initialized_fields)
                    .cloned()
                    .collect();
            }
        }
        for state in states {
            self.merge_declarations(&mut result, state);
        }
        result.current = result.declared.clone();
        result
    }

    fn exception_selector(&mut self, expression: &ast::Expr) -> bool {
        let catch_all = match expression {
            ast::Expr::Name(name) if self.is_exception_type(name.id.as_str()) => {
                matches!(name.id.as_str(), "Exception" | "BaseException")
            }
            ast::Expr::Tuple(tuple) if !tuple.elts.is_empty() => {
                let mut catch_all = false;
                for item in &tuple.elts {
                    catch_all |= self.exception_selector(item);
                }
                catch_all
            }
            _ => {
                self.error(
                    expression,
                    "except requires a supported exception type or tuple of exception types",
                );
                false
            }
        };
        self.remember(expression, Type::Error);
        catch_all
    }

    fn check_try(&mut self, attempt: &ast::StmtTry, scope: &mut Scope) -> Flow {
        let before = scope.clone();
        self.exception_entries.push(Vec::new());
        self.cleanup_entries.push(CleanupFrame {
            states: Vec::new(),
            return_states: Vec::new(),
            capture_exceptions: false,
        });
        let mut body_scope = before.clone();
        let body_flow = self.check_block(&attempt.body, &mut body_scope);
        let failures = self.exception_entries.pop().unwrap();
        self.cleanup_entries.last_mut().unwrap().capture_exceptions = true;
        let mut outcomes = Vec::new();
        if body_flow == Flow::Next {
            let mut normal_scope = body_scope.clone();
            let normal_flow = self.check_block(&attempt.orelse, &mut normal_scope);
            outcomes.push((normal_scope, normal_flow));
        } else if body_flow != Flow::Raise {
            outcomes.push((body_scope.clone(), body_flow));
        }

        let mut handler_seed = if failures.is_empty() {
            body_scope.clone()
        } else {
            self.intersect_scopes(&before, &failures)
        };
        self.merge_declarations(&mut handler_seed, &body_scope);
        let mut catches_all = false;
        for handler in &attempt.handlers {
            let ast::ExceptHandler::ExceptHandler(handler) = handler;
            if catches_all {
                self.error(handler, "an exception handler follows a catch-all handler");
            }
            catches_all |= match &handler.type_ {
                Some(selector) => self.exception_selector(selector),
                None => true,
            };
            let mut handler_scope = handler_seed.clone();
            handler_scope.exception_depth += 1;
            if let Some(name) = &handler.name {
                let name = name.to_string();
                if let Some(existing) = handler_scope.declared.get(&name) {
                    if !existing.is_exception() {
                        self.error(
                            handler,
                            format!(
                                "exception binding '{name}' requires Exception, found {existing}"
                            ),
                        );
                    }
                }
                handler_scope.declared.insert(name.clone(), Type::Error);
                let refined = match handler.type_.as_deref() {
                    Some(ast::Expr::Name(selector))
                        if self.exception_classes.contains_key(selector.id.as_str()) =>
                    {
                        Type::ExceptionClass(selector.id.to_string())
                    }
                    _ => Type::Error,
                };
                handler_scope.current.insert(name.clone(), refined);
                handler_scope.initialized.insert(name);
            }
            let handler_flow = self.check_block(&handler.body, &mut handler_scope);
            if let Some(name) = &handler.name {
                handler_scope.initialized.remove(name.as_str());
            }
            handler_scope.exception_depth = before.exception_depth;
            if !failures.is_empty() {
                outcomes.push((handler_scope.clone(), handler_flow));
            }
            self.merge_declarations(&mut body_scope, &handler_scope);
        }
        if !catches_all {
            if let Some(parent) = self.exception_entries.last_mut() {
                parent.extend(failures.iter().cloned());
            }
            outcomes.extend(failures.iter().cloned().map(|state| (state, Flow::Raise)));
        }

        let captured = self.cleanup_entries.pop().unwrap();
        let mut finalizer_entries = captured.states;
        finalizer_entries.extend(outcomes.iter().map(|(state, _)| state.clone()));
        let finalizer_seed = self.intersect_scopes(&body_scope, &finalizer_entries);
        let mut finalizer_scope = finalizer_seed.clone();
        let finalizer_flow = self.check_block(&attempt.finalbody, &mut finalizer_scope);
        if finalizer_flow != Flow::Next {
            *scope = finalizer_scope;
            return finalizer_flow;
        }
        for mut returned in captured.return_states {
            returned.initialized_fields.extend(
                finalizer_scope
                    .initialized_fields
                    .difference(&finalizer_seed.initialized_fields)
                    .cloned(),
            );
            if let Some(parent) = self.cleanup_entries.last_mut() {
                parent.return_states.push(returned.clone());
                parent.states.push(returned);
            } else {
                self.require_initialized_fields(&returned, attempt);
            }
        }
        let continuing = outcomes
            .iter()
            .filter(|(_, flow)| *flow == Flow::Next)
            .map(|(state, _)| state.clone())
            .collect::<Vec<_>>();
        *scope = if continuing.is_empty() {
            finalizer_scope.clone()
        } else {
            self.intersect_scopes(&before, &continuing)
        };
        self.merge_declarations(scope, &finalizer_scope);
        for name in finalizer_scope
            .initialized
            .difference(&finalizer_seed.initialized)
        {
            scope.initialized.insert(name.clone());
        }
        scope.current = scope.declared.clone();
        if !continuing.is_empty() {
            return Flow::Next;
        }
        let first = outcomes
            .first()
            .map(|(_, flow)| *flow)
            .unwrap_or(Flow::Next);
        if outcomes.iter().all(|(_, flow)| *flow == first) {
            first
        } else {
            Flow::Diverge
        }
    }

    fn check_with(
        &mut self,
        items: &[ast::WithItem],
        body: &[ast::Stmt],
        scope: &mut Scope,
        asynchronous: bool,
    ) -> Flow {
        if asynchronous && !scope.in_async {
            if let Some(item) = items.first() {
                self.error(&item.context_expr, "async with requires an async function");
            }
        }
        let before = scope.clone();
        let mut body_scope = scope.clone();
        let mut can_suppress = false;
        self.exception_entries.push(Vec::new());
        for item in items {
            let prior_failures = self.exception_entries.last().unwrap().len();
            let context = self.expression(&item.context_expr, &mut body_scope, None);
            let Type::Class(name) = context else {
                self.error(
                    &item.context_expr,
                    "context manager must be a class instance",
                );
                continue;
            };
            let class = self.classes[&name].clone();
            let (enter_name, exit_name) = if asynchronous {
                ("__aenter__", "__aexit__")
            } else {
                ("__enter__", "__exit__")
            };
            let Some(enter) = class.methods.get(enter_name) else {
                self.error(
                    &item.context_expr,
                    format!("class '{name}' has no {enter_name} method"),
                );
                continue;
            };
            let Some(exit) = class.methods.get(exit_name) else {
                self.error(
                    &item.context_expr,
                    format!("class '{name}' has no {exit_name} method"),
                );
                continue;
            };
            if enter.signature.parameters.len() != 1 {
                self.error(
                    &enter.definition,
                    format!("{enter_name} requires only its receiver"),
                );
            }
            let mut entered = method_result(enter);
            let mut exited = method_result(exit);
            if asynchronous {
                entered = match entered {
                    Type::Coroutine(result) | Type::Task(result) => *result,
                    _ => {
                        self.error(
                            &enter.definition,
                            "asynchronous enter must return an awaitable",
                        );
                        Type::None
                    }
                };
                exited = match exited {
                    Type::Coroutine(result) | Type::Task(result) => *result,
                    _ => {
                        self.error(
                            &exit.definition,
                            "asynchronous exit must return an awaitable",
                        );
                        Type::None
                    }
                };
            }
            let payload = [
                Type::union([Type::ErrorType, Type::None]),
                Type::union([Type::Error, Type::None]),
                Type::union([Type::Traceback, Type::None]),
            ];
            if exit.signature.parameters.len() != 4 {
                self.error(
                    &exit.definition,
                    format!("{exit_name} requires its receiver and three exception arguments"),
                );
            } else {
                for ((_, parameter), expected) in
                    exit.signature.parameters.iter().skip(1).zip(&payload)
                {
                    if !self.accepts(parameter, expected) {
                        self.error(
                            &exit.definition,
                            format!(
                                "{exit_name} parameter must accept {expected}, found {parameter}"
                            ),
                        );
                    }
                }
            }
            if !self.accepts(&Type::union([Type::Bool, Type::None]), &exited) {
                self.error(
                    &exit.definition,
                    format!("{exit_name} must return bool or None"),
                );
            }
            self.possible_exception(&body_scope);
            if !can_suppress {
                let entering_failures = self
                    .exception_entries
                    .last_mut()
                    .unwrap()
                    .drain(prior_failures..)
                    .collect::<Vec<_>>();
                let count = self.exception_entries.len();
                if count > 1 {
                    self.exception_entries[count - 2].extend(entering_failures);
                }
            }
            can_suppress |= self.accepts(&exited, &Type::Bool);
            if let Some(target) = &item.optional_vars {
                self.assign(target, &entered, &mut body_scope);
                if !matches!(&**target, ast::Expr::Name(_)) {
                    self.possible_exception(&body_scope);
                }
            }
        }
        let flow = self.check_block(body, &mut body_scope);
        let failures = self.exception_entries.pop().unwrap();
        if let Some(parent) = self.exception_entries.last_mut() {
            parent.extend(failures.iter().cloned());
        }
        let mut continuing = if flow == Flow::Next {
            vec![body_scope.clone()]
        } else {
            Vec::new()
        };
        if can_suppress {
            continuing.extend(failures);
        }
        if continuing.is_empty() {
            *scope = body_scope;
            flow
        } else {
            *scope = self.intersect_scopes(&before, &continuing);
            self.merge_declarations(scope, &body_scope);
            Flow::Next
        }
    }

    fn merge_branches(
        &mut self,
        destination: &mut Scope,
        left: &Scope,
        right: &Scope,
        left_flow: Flow,
        right_flow: Flow,
    ) {
        self.merge_declarations(destination, left);
        self.merge_declarations(destination, right);
        destination.initialized = match (left_flow == Flow::Next, right_flow == Flow::Next) {
            (true, false) => left.initialized.clone(),
            (false, true) => right.initialized.clone(),
            _ => left
                .initialized
                .intersection(&right.initialized)
                .cloned()
                .collect(),
        };
        destination.initialized_fields = match (left_flow == Flow::Next, right_flow == Flow::Next) {
            (true, false) => left.initialized_fields.clone(),
            (false, true) => right.initialized_fields.clone(),
            _ => left
                .initialized_fields
                .intersection(&right.initialized_fields)
                .cloned()
                .collect(),
        };
        destination.current = match (left_flow == Flow::Next, right_flow == Flow::Next) {
            (true, false) => left.current.clone(),
            (false, true) => right.current.clone(),
            _ => destination.declared.clone(),
        };
        for (name, ty) in &destination.declared {
            destination
                .current
                .entry(name.clone())
                .or_insert_with(|| ty.clone());
        }
    }

    fn target_type(&mut self, target: &ast::Expr, scope: &mut Scope) -> Option<Type> {
        match target {
            ast::Expr::Name(name) => scope
                .declared
                .get(name.id.as_str())
                .or_else(|| {
                    if self.project_modules {
                        self.globals.get(name.id.as_str())
                    } else {
                        None
                    }
                })
                .cloned(),
            ast::Expr::Subscript(subscript) => {
                let container = self.expression(&subscript.value, scope, None);
                match container {
                    Type::List(element) => Some(*element),
                    Type::Dict(_, value) => Some(*value),
                    _ => None,
                }
            }
            ast::Expr::Tuple(tuple) => tuple
                .elts
                .iter()
                .map(|item| self.target_type(item, scope))
                .collect::<Option<Vec<_>>>()
                .map(Type::Tuple),
            ast::Expr::Attribute(attribute) => {
                let receiver = self.expression(&attribute.value, scope, None);
                if let Some(ty) = self.exception_target_type(attribute, &receiver) {
                    return Some(ty);
                }
                if let Type::Class(name) | Type::ClassObject(name) = &receiver {
                    if let Some(property) = self
                        .classes
                        .get(name)
                        .and_then(|class| class.properties.get(attribute.attr.as_str()))
                        .cloned()
                    {
                        if matches!(receiver, Type::ClassObject(_)) {
                            self.error(
                                target,
                                "assigning a class property descriptor is not implemented",
                            );
                            return None;
                        }
                        if let Some(setter) = property.setter {
                            return setter.signature.parameters.get(1).map(|(_, ty)| ty.clone());
                        }
                        self.error(
                            target,
                            format!("property '{}' is read-only", attribute.attr),
                        );
                        return None;
                    }
                    let field = self
                        .classes
                        .get(name)
                        .and_then(|class| class.fields.get(attribute.attr.as_str()))
                        .cloned();
                    if field.is_none() {
                        self.error(
                            target,
                            format!("class '{name}' has no declared field '{}'", attribute.attr),
                        );
                    }
                    field
                } else {
                    self.error(
                        target,
                        "field assignment requires a class instance or class object",
                    );
                    None
                }
            }
            _ => None,
        }
    }

    fn assign(&mut self, target: &ast::Expr, actual: &Type, scope: &mut Scope) {
        match target {
            ast::Expr::Name(name) => {
                let name = name.id.to_string();
                scope.used_names.insert(name.clone());
                if let Some(expected) = scope
                    .declared
                    .get(&name)
                    .or_else(|| {
                        if self.project_modules {
                            self.globals.get(&name)
                        } else {
                            None
                        }
                    })
                    .cloned()
                {
                    self.require(target, &expected, actual);
                    scope.current.insert(name.clone(), expected.clone());
                    scope.initialized.insert(name);
                    self.remember(target, expected);
                } else {
                    self.error(
                        target,
                        format!("variable '{name}' requires a type annotation before assignment"),
                    );
                }
            }
            ast::Expr::Tuple(tuple) => {
                if let Type::Tuple(items) = actual {
                    if items.len() == tuple.elts.len() {
                        for (target, item) in tuple.elts.iter().zip(items) {
                            self.assign(target, item, scope);
                        }
                    } else {
                        self.error(target, "unpacking target and tuple have different lengths");
                    }
                } else {
                    self.error(target, "unpacking currently requires a fixed tuple type");
                }
                self.remember(target, actual.clone());
            }
            ast::Expr::Subscript(subscript) => {
                let container = self.expression(&subscript.value, scope, None);
                let expected = match container {
                    Type::List(element) => {
                        let index = self.expression(&subscript.slice, scope, Some(&Type::Int));
                        self.require(&subscript.slice, &Type::Int, &index);
                        Some(*element)
                    }
                    Type::Dict(key, value) => {
                        let index = self.expression(&subscript.slice, scope, Some(&key));
                        self.require(&subscript.slice, &key, &index);
                        Some(*value)
                    }
                    other => {
                        self.error(target, format!("{other} does not support item assignment"));
                        None
                    }
                };
                if let Some(expected) = expected {
                    self.require(target, &expected, actual);
                    self.remember(target, expected);
                }
            }
            ast::Expr::Attribute(attribute) => {
                if self.assign_exception_attribute(attribute, actual, scope) {
                    return;
                }
                if let Some(expected) = self.target_type(target, scope) {
                    self.require(target, &expected, actual);
                    self.remember(target, expected);
                    if matches!(&*attribute.value, ast::Expr::Name(name) if scope.receiver_name.as_deref() == Some(name.id.as_str()))
                    {
                        scope.initialized_fields.insert(attribute.attr.to_string());
                    }
                }
            }
            _ => self.error(target, "unsupported assignment target"),
        }
    }

    fn expression(
        &mut self,
        expression: &ast::Expr,
        scope: &mut Scope,
        expected: Option<&Type>,
    ) -> Type {
        let ty = match expression {
            ast::Expr::Constant(constant) => match &constant.value {
                ast::Constant::Int(value) => {
                    if value.to_string().parse::<i64>().is_err() {
                        self.error(
                            expression,
                            "integer literal is outside the signed 64-bit range",
                        );
                    }
                    Type::Int
                }
                ast::Constant::Float(_) => Type::Float,
                ast::Constant::Bool(_) => Type::Bool,
                ast::Constant::Str(_) => Type::Str,
                ast::Constant::Bytes(_) => Type::Bytes,
                ast::Constant::None => Type::None,
                _ => {
                    self.error(expression, "this constant type is not implemented");
                    Type::None
                }
            },
            ast::Expr::Name(name) => {
                let identifier = name.id.as_str();
                scope.used_names.insert(identifier.to_owned());
                if let Some(ty) = scope.current.get(identifier).cloned() {
                    if !scope.initialized.contains(identifier) {
                        self.error(
                            expression,
                            format!("variable '{identifier}' may be read before initialization"),
                        );
                    }
                    ty
                } else if self.project_modules && self.globals.contains_key(identifier) {
                    self.globals[identifier].clone()
                } else if let Some(signature) = self.functions.get(identifier) {
                    let returned = if self.async_functions.contains(identifier) {
                        Type::Coroutine(Box::new(signature.return_type.clone()))
                    } else {
                        signature.return_type.clone()
                    };
                    Type::Function(
                        signature
                            .parameters
                            .iter()
                            .map(|(_, ty)| ty.clone())
                            .collect(),
                        Box::new(returned),
                    )
                } else if self.classes.contains_key(identifier) {
                    Type::ClassObject(identifier.to_owned())
                } else if let Some(function) = self.sdk_function(identifier) {
                    Type::Function(
                        function
                            .signature
                            .parameters
                            .into_iter()
                            .map(|(_, ty)| ty)
                            .collect(),
                        Box::new(function.signature.return_type),
                    )
                } else if self.is_exception_type(identifier) {
                    Type::ErrorType
                } else {
                    self.error(expression, format!("unknown name '{identifier}'"));
                    Type::None
                }
            }
            ast::Expr::BinOp(operation) => {
                let left = self.expression(&operation.left, scope, None);
                let right = self.expression(&operation.right, scope, None);
                self.possible_exception(scope);
                self.binary_type(expression, &left, &operation.op, &right, &operation.right)
            }
            ast::Expr::UnaryOp(operation) => {
                let minimum_integer = operation.op == ast::UnaryOp::USub
                    && matches!(&*operation.operand, ast::Expr::Constant(value)
                        if matches!(&value.value, ast::Constant::Int(integer) if integer.to_string() == "9223372036854775808"));
                let operand = if minimum_integer {
                    self.remember(&operation.operand, Type::Int)
                } else {
                    self.expression(&operation.operand, scope, None)
                };
                if operation.op != ast::UnaryOp::Not {
                    self.possible_exception(scope);
                }
                match operation.op {
                    ast::UnaryOp::Not => Type::Bool,
                    ast::UnaryOp::Invert if matches!(operand, Type::Int | Type::Bool) => Type::Int,
                    ast::UnaryOp::UAdd | ast::UnaryOp::USub if operand.is_numeric() => {
                        if operand == Type::Float {
                            Type::Float
                        } else {
                            Type::Int
                        }
                    }
                    _ => {
                        self.error(
                            expression,
                            format!("unary operator is not defined for {operand}"),
                        );
                        Type::None
                    }
                }
            }
            ast::Expr::BoolOp(operation) => {
                let values = operation
                    .values
                    .iter()
                    .map(|value| self.expression(value, scope, expected))
                    .collect::<Vec<_>>();
                Type::union(values)
            }
            ast::Expr::Compare(comparison) => {
                let mut left = self.expression(&comparison.left, scope, None);
                for (operator, right) in comparison.ops.iter().zip(&comparison.comparators) {
                    let right_type = self.expression(right, scope, None);
                    let valid = match operator {
                        ast::CmpOp::Is | ast::CmpOp::IsNot => true,
                        ast::CmpOp::In | ast::CmpOp::NotIn => {
                            right_type
                                .iterable_element()
                                .is_some_and(|element| self.accepts(&element, &left))
                                || matches!(&right_type,Type::Tuple(items) if items.is_empty())
                        }
                        ast::CmpOp::Eq | ast::CmpOp::NotEq => true,
                        _ => {
                            (left.is_numeric() && right_type.is_numeric())
                                || (left == Type::Str && right_type == Type::Str)
                                || (left == right_type
                                    && left != Type::None
                                    && left.supports_ordering())
                                || (matches!(&left, Type::Tuple(_) | Type::TupleVar(_))
                                    && matches!(&right_type, Type::Tuple(_) | Type::TupleVar(_))
                                    && left.supports_ordering()
                                    && right_type.supports_ordering())
                        }
                    };
                    if !valid {
                        self.error(
                            right,
                            format!("comparison is not defined for {left} and {right_type}"),
                        );
                    }
                    left = right_type;
                }
                Type::Bool
            }
            ast::Expr::IfExp(conditional) => {
                self.expression(&conditional.test, scope, None);
                let mut then_scope = scope.clone();
                let mut else_scope = scope.clone();
                self.narrow_condition(&conditional.test, &mut then_scope, &mut else_scope);
                let then_type = self.expression(&conditional.body, &mut then_scope, expected);
                let else_type = self.expression(&conditional.orelse, &mut else_scope, expected);
                Type::union([then_type, else_type])
            }
            ast::Expr::List(list) => {
                let item_context = match expected {
                    Some(Type::List(item)) => Some(&**item),
                    _ => None,
                };
                let item = self.collection_items(&list.elts, expression, scope, item_context);
                Type::List(Box::new(item))
            }
            ast::Expr::Set(set) => {
                let item_context = match expected {
                    Some(Type::Set(item)) => Some(&**item),
                    _ => None,
                };
                let item = self.collection_items(&set.elts, expression, scope, item_context);
                if !item.is_hashable() {
                    self.error(
                        expression,
                        format!("set element type {item} is not hashable"),
                    );
                }
                Type::Set(Box::new(item))
            }
            ast::Expr::Tuple(tuple) => {
                let context = match expected {
                    Some(Type::Tuple(items)) => Some(items),
                    _ => None,
                };
                if let Some(Type::TupleVar(item)) = expected {
                    for value in &tuple.elts {
                        let actual = self.expression(value, scope, Some(item));
                        self.require(value, item, &actual);
                    }
                    return self.remember(expression, Type::TupleVar(item.clone()));
                }
                if tuple.elts.len() > 12 {
                    self.error(expression,"fixed tuples support at most 12 elements; use tuple[T, ...] for longer tuples");
                }
                Type::Tuple(
                    tuple
                        .elts
                        .iter()
                        .enumerate()
                        .map(|(index, item)| {
                            self.expression(item, scope, context.and_then(|items| items.get(index)))
                        })
                        .collect(),
                )
            }
            ast::Expr::Dict(dictionary) => self.dictionary(dictionary, expression, scope, expected),
            ast::Expr::Subscript(subscript) => {
                if let Some(ty) = self.guarded_import_expression(subscript, scope, expected) {
                    ty
                } else {
                    self.subscript(subscript, expression, scope)
                }
            }
            ast::Expr::Call(call) => self.call(call, expression, scope, expected),
            ast::Expr::Yield(yielded) => {
                let returned = self.yield_type(yielded, scope);
                self.possible_exception(scope);
                returned
            }
            ast::Expr::YieldFrom(yielded) => {
                let returned = self.yield_from_type(yielded, scope);
                self.possible_exception(scope);
                returned
            }
            ast::Expr::Await(awaited) => {
                let result = self.await_type(awaited, scope);
                self.possible_exception(scope);
                result
            }
            ast::Expr::Attribute(attribute) => {
                let is_super = matches!(&*attribute.value,ast::Expr::Call(call) if matches!(&*call.func,ast::Expr::Name(name) if name.id.as_str()=="super"));
                if is_super {
                    self.super_access_depth += 1;
                }
                let receiver = self.expression(&attribute.value, scope, None);
                if is_super {
                    self.super_access_depth -= 1;
                    if matches!(&receiver,Type::Class(name)|Type::ClassObject(name) if self.classes.get(name).is_some_and(|class|class.methods.contains_key(attribute.attr.as_str())))
                    {
                        self.error(
                            expression,
                            "a bound super method cannot be saved; call it directly",
                        );
                    }
                }
                self.attribute_type(expression, attribute, &receiver, scope)
            }
            ast::Expr::Lambda(lambda) => {
                let Some(Type::Function(parameters, result)) = expected else {
                    self.error(
                        expression,
                        "lambda requires an explicit Callable type context",
                    );
                    return self.remember(expression, Type::None);
                };
                let arguments = lambda
                    .args
                    .posonlyargs
                    .iter()
                    .chain(&lambda.args.args)
                    .collect::<Vec<_>>();
                if arguments.len() != parameters.len()
                    || lambda.args.vararg.is_some()
                    || lambda.args.kwarg.is_some()
                    || !lambda.args.kwonlyargs.is_empty()
                {
                    self.error(
                        expression,
                        "lambda parameters do not match its Callable type",
                    );
                }
                let mut lambda_scope = scope.clone();
                lambda_scope.in_async = false;
                lambda_scope.generator = None;
                for (argument, ty) in arguments.iter().zip(parameters) {
                    let name = argument.def.arg.to_string();
                    lambda_scope.declared.insert(name.clone(), ty.clone());
                    lambda_scope.current.insert(name.clone(), ty.clone());
                    lambda_scope.initialized.insert(name);
                }
                let actual = self.expression(&lambda.body, &mut lambda_scope, Some(result));
                self.require(&lambda.body, result, &actual);
                Type::Function(parameters.clone(), result.clone())
            }
            ast::Expr::JoinedStr(joined) => {
                for value in &joined.values {
                    self.expression(value, scope, None);
                }
                Type::Str
            }
            ast::Expr::FormattedValue(formatted) => {
                self.expression(&formatted.value, scope, None);
                if let Some(specification) = &formatted.format_spec {
                    self.expression(specification, scope, Some(&Type::Str));
                }
                Type::Str
            }
            ast::Expr::ListComp(comprehension) => {
                let item_context = match expected {
                    Some(Type::List(item)) => Some(&**item),
                    _ => None,
                };
                let mut comprehension_scope = scope.clone();
                self.comprehensions(&comprehension.generators, &mut comprehension_scope);
                Type::List(Box::new(self.expression(
                    &comprehension.elt,
                    &mut comprehension_scope,
                    item_context,
                )))
            }
            ast::Expr::SetComp(comprehension) => {
                let item_context = match expected {
                    Some(Type::Set(item)) => Some(&**item),
                    _ => None,
                };
                let mut comprehension_scope = scope.clone();
                self.comprehensions(&comprehension.generators, &mut comprehension_scope);
                let item =
                    self.expression(&comprehension.elt, &mut comprehension_scope, item_context);
                if !item.is_hashable() {
                    self.error(
                        expression,
                        format!("set element type {item} is not hashable"),
                    );
                }
                Type::Set(Box::new(item))
            }
            ast::Expr::DictComp(comprehension) => {
                let mut comprehension_scope = scope.clone();
                self.comprehensions(&comprehension.generators, &mut comprehension_scope);
                let (key_context, value_context) = match expected {
                    Some(Type::Dict(key, value)) => (Some(&**key), Some(&**value)),
                    _ => (None, None),
                };
                let key =
                    self.expression(&comprehension.key, &mut comprehension_scope, key_context);
                let value = self.expression(
                    &comprehension.value,
                    &mut comprehension_scope,
                    value_context,
                );
                if !key.is_hashable() {
                    self.error(
                        expression,
                        format!("dictionary key type {key} is not hashable"),
                    );
                }
                Type::Dict(Box::new(key), Box::new(value))
            }
            _ => {
                self.error(
                    expression,
                    "this expression is not implemented by the native compiler yet",
                );
                Type::None
            }
        };
        self.remember(expression, ty)
    }

    fn collection_items(
        &mut self,
        items: &[ast::Expr],
        node: &ast::Expr,
        scope: &mut Scope,
        expected: Option<&Type>,
    ) -> Type {
        if items.is_empty() {
            return expected.cloned().unwrap_or_else(|| {
                self.error(
                    node,
                    "empty container requires an explicit element type context",
                );
                Type::None
            });
        }
        let types = items
            .iter()
            .map(|item| self.expression(item, scope, expected))
            .collect::<Vec<_>>();
        if let Some(expected) = expected {
            for (item, actual) in items.iter().zip(&types) {
                self.require(item, expected, actual);
            }
            expected.clone()
        } else {
            Type::union(types)
        }
    }

    fn dictionary(
        &mut self,
        dictionary: &ast::ExprDict,
        expression: &ast::Expr,
        scope: &mut Scope,
        expected: Option<&Type>,
    ) -> Type {
        let (key_context, value_context) = match expected {
            Some(Type::Dict(key, value)) => (Some(&**key), Some(&**value)),
            _ => (None, None),
        };
        let mut keys = Vec::new();
        let mut values = Vec::new();
        for (key, value) in dictionary.keys.iter().zip(&dictionary.values) {
            if let Some(key) = key {
                let actual = self.expression(key, scope, key_context);
                if let Some(expected) = key_context {
                    self.require(key, expected, &actual);
                }
                keys.push(actual);
            } else {
                self.error(expression, "dictionary unpacking is not implemented");
            }
            let actual = self.expression(value, scope, value_context);
            if let Some(expected) = value_context {
                self.require(value, expected, &actual);
            }
            values.push(actual);
        }
        let key = key_context.cloned().unwrap_or_else(|| Type::union(keys));
        let value = value_context
            .cloned()
            .unwrap_or_else(|| Type::union(values));
        if dictionary.keys.is_empty() && expected.is_none() {
            self.error(
                expression,
                "empty dictionary requires an explicit key and value type context",
            );
        }
        if !key.is_hashable() {
            self.error(
                expression,
                format!("dictionary key type {key} is not hashable"),
            );
        }
        Type::Dict(Box::new(key), Box::new(value))
    }

    fn subscript(
        &mut self,
        subscript: &ast::ExprSubscript,
        expression: &ast::Expr,
        scope: &mut Scope,
    ) -> Type {
        let receiver = self.expression(&subscript.value, scope, None);
        self.possible_exception(scope);
        if let ast::Expr::Slice(slice) = &*subscript.slice {
            for bound in [&slice.lower, &slice.upper, &slice.step]
                .into_iter()
                .flatten()
            {
                let actual = self.expression(bound, scope, Some(&Type::Int));
                self.require(bound, &Type::Int, &actual);
            }
            if let Type::Tuple(items) = &receiver {
                let mut bounds = Vec::new();
                for bound in [&slice.lower, &slice.upper, &slice.step] {
                    match bound {
                        Some(bound) => match integer_constant(bound) {
                            Some(value) => bounds.push(Some(value)),
                            None => {
                                let result = Type::TupleVar(Box::new(if items.is_empty() {
                                    Type::None
                                } else {
                                    Type::union(items.clone())
                                }));
                                self.remember(&subscript.slice, result.clone());
                                return result;
                            }
                        },
                        None => bounds.push(None),
                    }
                }
                let positions = match pyrustc_runtime::slice_positions(
                    items.len(),
                    bounds[0],
                    bounds[1],
                    bounds[2],
                ) {
                    Ok(positions) => positions,
                    Err(error) => {
                        self.error(expression, error.to_string());
                        return Type::None;
                    }
                };
                let result = Type::Tuple(
                    positions
                        .into_iter()
                        .map(|index| items[index].clone())
                        .collect(),
                );
                self.remember(&subscript.slice, result.clone());
                return result;
            }
            if matches!(
                receiver,
                Type::List(_) | Type::Str | Type::Bytes | Type::TupleVar(_)
            ) {
                self.remember(&subscript.slice, receiver.clone());
                return receiver;
            }
            self.error(expression, format!("{receiver} does not support slicing"));
            return Type::None;
        }
        let index = self.expression(&subscript.slice, scope, None);
        match receiver {
            Type::List(item) | Type::TupleVar(item) => {
                self.require(&subscript.slice, &Type::Int, &index);
                *item
            }
            Type::Str => {
                self.require(&subscript.slice, &Type::Int, &index);
                Type::Str
            }
            Type::Bytes => {
                self.require(&subscript.slice, &Type::Int, &index);
                Type::Int
            }
            Type::Tuple(items) => {
                self.require(&subscript.slice, &Type::Int, &index);
                if let Some(index) = integer_constant(&subscript.slice) {
                    let adjusted = if index < 0 {
                        items.len() as i64 + index
                    } else {
                        index
                    };
                    match usize::try_from(adjusted)
                        .ok()
                        .and_then(|index| items.get(index))
                        .cloned()
                    {
                        Some(ty) => ty,
                        None => {
                            self.error(expression, "tuple index is outside its fixed length");
                            Type::None
                        }
                    }
                } else {
                    Type::union(items)
                }
            }
            Type::Dict(key, value) => {
                self.require(&subscript.slice, &key, &index);
                *value
            }
            other => {
                self.error(expression, format!("{other} does not support indexing"));
                Type::None
            }
        }
    }

    fn binary_type(
        &mut self,
        expression: &ast::Expr,
        left: &Type,
        operator: &ast::Operator,
        right: &Type,
        right_expression: &ast::Expr,
    ) -> Type {
        use ast::Operator;
        if *operator == Operator::Add {
            if let Some(result) = left.tuple_concat_type(right) {
                return result;
            }
        }
        if *operator == Operator::Add && left == right && matches!(left, Type::Str | Type::List(_))
        {
            return left.clone();
        }
        if *operator == Operator::Mult {
            if *right == Type::Int {
                if let Some(result) = left.tuple_repeat_type() {
                    return result;
                }
            }
            if *left == Type::Int {
                if let Some(result) = right.tuple_repeat_type() {
                    return result;
                }
            }
            if matches!(left, Type::Str | Type::List(_)) && *right == Type::Int {
                return left.clone();
            }
            if *left == Type::Int && matches!(right, Type::Str | Type::List(_)) {
                return right.clone();
            }
        }
        if left.is_numeric() && right.is_numeric() {
            return match operator {
                Operator::Div => Type::Float,
                Operator::Pow if *left != Type::Float && *right != Type::Float => {
                    match integer_constant(right_expression) {
                        Some(power) if power >= 0 => Type::Int,
                        Some(_) => Type::Float,
                        None => Type::union([Type::Int, Type::Float]),
                    }
                }
                Operator::BitAnd
                | Operator::BitOr
                | Operator::BitXor
                | Operator::LShift
                | Operator::RShift => {
                    if *left == Type::Float || *right == Type::Float {
                        self.error(expression, "bitwise operators require integer operands");
                    }
                    if *left == Type::Bool
                        && *right == Type::Bool
                        && matches!(
                            operator,
                            Operator::BitAnd | Operator::BitOr | Operator::BitXor
                        )
                    {
                        Type::Bool
                    } else {
                        Type::Int
                    }
                }
                Operator::MatMult => {
                    self.error(
                        expression,
                        "matrix multiplication is not implemented for scalar types",
                    );
                    Type::None
                }
                _ if *left == Type::Float || *right == Type::Float => Type::Float,
                _ => Type::Int,
            };
        }
        self.error(
            expression,
            format!("binary operator is not defined for {left} and {right}"),
        );
        Type::None
    }

    fn call(
        &mut self,
        call: &ast::ExprCall,
        expression: &ast::Expr,
        scope: &mut Scope,
        expected: Option<&Type>,
    ) -> Type {
        self.possible_exception(scope);
        if let ast::Expr::Name(name) = &*call.func {
            let identifier = name.id.as_str();
            if identifier == "super" && !scope.declared.contains_key(identifier) {
                if self.super_access_depth == 0 {
                    self.error(expression,"a super proxy cannot be saved or passed; access a method or property directly");
                }
                self.require_arity(expression, call.args.len() + call.keywords.len(), 0);
                if scope.current_class.is_some() && scope.receiver_name.is_none() {
                    self.error(
                        expression,
                        "zero-argument super requires an instance or class receiver",
                    );
                    return Type::None;
                }
                if let Some(owner) = &scope.current_class {
                    if let Some(info) = self.exception_classes.get(owner) {
                        let returned = info
                            .mro
                            .get(1)
                            .map(|base| {
                                if self.exception_classes.contains_key(base) {
                                    Type::ExceptionClass(base.clone())
                                } else {
                                    Type::Error
                                }
                            })
                            .unwrap_or(Type::Error);
                        self.remember(
                            &call.func,
                            Type::Function(Vec::new(), Box::new(returned.clone())),
                        );
                        return returned;
                    }
                    let base = self.classes[owner].mro.get(1).unwrap_or(owner).clone();
                    let returned = if scope
                        .receiver_name
                        .as_ref()
                        .and_then(|name| scope.current.get(name))
                        .is_some_and(|ty| matches!(ty, Type::ClassObject(_)))
                    {
                        Type::ClassObject(base)
                    } else {
                        Type::Class(base)
                    };
                    self.remember(
                        &call.func,
                        Type::Function(Vec::new(), Box::new(returned.clone())),
                    );
                    return returned;
                }
                self.error(expression, "zero-argument super requires a method context");
                return Type::None;
            }
            if !scope.declared.contains_key(identifier) && self.classes.contains_key(identifier) {
                return self.class_constructor_call(identifier, call, expression, scope);
            }
            if !scope.declared.contains_key(identifier) && !self.functions.contains_key(identifier)
            {
                if let Some(result) =
                    self.builtin_call(identifier, call, expression, scope, expected)
                {
                    return result;
                }
            }
            if let Some(signature) = self
                .functions
                .get(identifier)
                .filter(|_| !scope.declared.contains_key(identifier))
                .cloned()
            {
                let returned = if self.async_functions.contains(identifier) {
                    Type::Coroutine(Box::new(signature.return_type.clone()))
                } else {
                    signature.return_type.clone()
                };
                self.remember(
                    &call.func,
                    Type::Function(
                        signature
                            .parameters
                            .iter()
                            .map(|(_, ty)| ty.clone())
                            .collect(),
                        Box::new(returned.clone()),
                    ),
                );
                self.check_arguments(call, &signature.parameters, scope, Some(identifier));
                return returned;
            }
        }
        if let ast::Expr::Attribute(attribute) = &*call.func {
            let is_super = matches!(&*attribute.value,ast::Expr::Call(call) if matches!(&*call.func,ast::Expr::Name(name) if name.id.as_str()=="super"));
            if is_super {
                self.super_access_depth += 1;
            }
            let receiver = self.expression(&attribute.value, scope, None);
            if is_super {
                self.super_access_depth -= 1;
            }
            if matches!(&receiver,Type::Class(name) if self.classes[name].properties.contains_key(attribute.attr.as_str()))
            {
                let callable = self.attribute_type(&call.func, attribute, &receiver, scope);
                self.remember(&call.func, callable.clone());
                if let Type::Function(parameters, result) = callable {
                    let parameters = parameters
                        .into_iter()
                        .enumerate()
                        .map(|(index, ty)| (format!("arg{index}"), ty))
                        .collect::<Vec<_>>();
                    self.check_arguments(call, &parameters, scope, None);
                    return *result;
                }
                self.error(
                    expression,
                    format!("property value {callable} is not callable"),
                );
                return Type::None;
            }
            return self.method_call(&receiver, attribute.attr.as_str(), call, expression, scope);
        }
        let function = self.expression(&call.func, scope, None);
        if function == Type::ErrorType {
            for argument in &call.args {
                if let ast::Expr::Starred(star) = argument {
                    self.expression(&star.value, scope, None);
                } else {
                    self.expression(argument, scope, None);
                }
            }
            for keyword in &call.keywords {
                self.expression(&keyword.value, scope, None);
            }
            self.error(expression,"dynamic construction through type[Exception] is not implemented; use a statically named exception class");
            return Type::Error;
        }
        if let Type::ClassObject(name) = &function {
            return self.class_constructor_call(name, call, expression, scope);
        }
        if let Type::Function(parameters, result) = function {
            let parameters = parameters
                .into_iter()
                .enumerate()
                .map(|(index, ty)| (format!("arg{index}"), ty))
                .collect::<Vec<_>>();
            self.check_arguments(call, &parameters, scope, None);
            *result
        } else {
            self.error(expression, format!("{function} is not callable"));
            for argument in &call.args {
                self.expression(argument, scope, None);
            }
            Type::None
        }
    }

    fn check_arguments(
        &mut self,
        call: &ast::ExprCall,
        parameters: &[(String, Type)],
        scope: &mut Scope,
        name: Option<&str>,
    ) {
        if name.is_none() && self.check_opaque_unpacking(call, parameters, scope) {
            return;
        }
        if let Some((function, layout)) = name.and_then(|function| {
            self.call_layouts
                .get(function)
                .cloned()
                .map(|layout| (function, layout))
        }) {
            self.check_shaped_arguments(call, parameters, scope, function, &layout);
            return;
        }
        let mut supplied = BTreeSet::new();
        for (index, argument) in call.args.iter().enumerate() {
            let context = parameters.get(index).map(|(_, ty)| ty);
            let actual = self.expression(argument, scope, context);
            if let Some((parameter, expected)) = parameters.get(index) {
                self.require(argument, expected, &actual);
                supplied.insert(parameter.clone());
            } else {
                self.error(argument, "too many positional arguments");
            }
        }
        for keyword in &call.keywords {
            let Some(argument_name) = keyword.arg.as_ref().map(|name| name.as_str()) else {
                self.error(
                    &keyword.value,
                    "keyword dictionary unpacking is not implemented",
                );
                self.expression(&keyword.value, scope, None);
                continue;
            };
            if name.is_none() {
                self.error(
                    &keyword.value,
                    "Callable values require positional arguments",
                );
            }
            if name
                .and_then(|function| self.positional_only.get(function))
                .is_some_and(|parameters| parameters.contains(argument_name))
            {
                self.error(
                    &keyword.value,
                    format!("'{argument_name}' is a positional-only parameter"),
                );
            }
            if let Some((parameter, expected)) = parameters
                .iter()
                .find(|(parameter, _)| parameter == argument_name)
            {
                if !supplied.insert(parameter.clone()) {
                    self.error(
                        &keyword.value,
                        format!("multiple values for parameter '{parameter}'"),
                    );
                }
                let actual = self.expression(&keyword.value, scope, Some(expected));
                self.require(&keyword.value, expected, &actual);
            } else {
                self.error(
                    &keyword.value,
                    format!("unknown parameter '{argument_name}'"),
                );
                self.expression(&keyword.value, scope, None);
            }
        }
        for (parameter, _) in parameters {
            let has_default = name
                .and_then(|function| self.defaults.get(function))
                .is_some_and(|defaults| defaults.contains(parameter));
            if !supplied.contains(parameter) && !has_default {
                self.diagnostics.push(diagnostic(
                    self.source,
                    self.filename,
                    call.start().into(),
                    format!("missing argument '{parameter}'"),
                ));
            }
        }
    }

    fn builtin_call(
        &mut self,
        name: &str,
        call: &ast::ExprCall,
        expression: &ast::Expr,
        scope: &mut Scope,
        expected: Option<&Type>,
    ) -> Option<Type> {
        if let Some(result) = self.import_builtin_call(name, call, expression, scope) {
            return Some(result);
        }
        if let Some(returned) = self.sdk_builtin_call(name, call, scope) {
            return Some(returned);
        }
        if let Some(returned) = self.reflection_builtin_call(name, call, expression, scope) {
            return Some(returned);
        }
        if let Some(returned) = self.generator_builtin_call(name, call, expression, scope) {
            return Some(returned);
        }
        if let Some(returned) = self.thread_builtin_call(name, call, expression, scope, expected) {
            return Some(returned);
        }
        if let Some(returned) = self.async_builtin_call(name, call, expression, scope) {
            return Some(returned);
        }
        if self.is_exception_type(name) {
            return Some(self.exception_constructor_type(name, call, expression, scope));
        }
        let supported = matches!(
            name,
            "print"
                | "input"
                | "repr"
                | "len"
                | "range"
                | "str"
                | "int"
                | "float"
                | "bool"
                | "abs"
                | "min"
                | "max"
                | "sum"
                | "list"
                | "set"
                | "dict"
                | "isinstance"
        );
        if !supported {
            return None;
        }
        self.remember(&call.func, Type::Function(Vec::new(), Box::new(Type::None)));
        if name == "isinstance" {
            if call.args.len() != 2 || !call.keywords.is_empty() {
                self.error(
                    expression,
                    "isinstance requires a value and an explicit type",
                );
            }
            if let Some(value) = call.args.first() {
                self.expression(value, scope, None);
            }
            if let Some(annotation) = call.args.get(1) {
                self.plain_annotation(annotation);
            }
            return Some(Type::Bool);
        }
        let arguments = call
            .args
            .iter()
            .map(|argument| self.expression(argument, scope, None))
            .collect::<Vec<_>>();
        for keyword in &call.keywords {
            let actual = self.expression(&keyword.value, scope, Some(&Type::Str));
            if name == "print"
                && keyword
                    .arg
                    .as_ref()
                    .is_some_and(|name| matches!(name.as_str(), "sep" | "end"))
            {
                self.require(&keyword.value, &Type::Str, &actual);
            } else {
                self.error(
                    &keyword.value,
                    format!("unsupported keyword for built-in '{name}'"),
                );
            }
        }
        let result = match name {
            "print" => Type::None,
            "repr" => {
                self.require_arity(expression, arguments.len(), 1);
                Type::Str
            }
            "input" => {
                if arguments.len() > 1 {
                    self.error(expression, "input accepts zero or one string prompt");
                }
                for (argument, actual) in call.args.iter().zip(&arguments) {
                    self.require(argument, &Type::Str, actual);
                }
                Type::Str
            }
            "range" => {
                if !(1..=3).contains(&arguments.len()) {
                    self.error(
                        expression,
                        "range requires one, two, or three integer arguments",
                    );
                }
                for (argument, actual) in call.args.iter().zip(&arguments) {
                    self.require(argument, &Type::Int, actual);
                }
                Type::Range
            }
            "len" => {
                self.require_arity(expression, arguments.len(), 1);
                if let Some(ty) = arguments.first() {
                    let class_length = matches!(ty, Type::Class(name) if self.classes.get(name).is_some_and(|class| class.methods.contains_key("__len__")));
                    if !class_length
                        && !matches!(
                            ty,
                            Type::Str
                                | Type::Bytes
                                | Type::List(_)
                                | Type::Tuple(_)
                                | Type::TupleVar(_)
                                | Type::Dict(_, _)
                                | Type::DictView(_, _)
                                | Type::Set(_)
                                | Type::Range
                        )
                    {
                        self.error(expression, format!("len is not defined for {ty}"));
                    }
                }
                Type::Int
            }
            "str" | "bool" => {
                if arguments.len() > 1 {
                    self.error(expression, format!("{name} accepts at most one argument"));
                }
                if name == "str" { Type::Str } else { Type::Bool }
            }
            "int" | "float" => {
                if arguments.len() > 1 {
                    self.error(
                        expression,
                        format!("{name} accepts at most one argument in this compiler"),
                    );
                }
                if let Some(ty) = arguments.first() {
                    if !ty.is_numeric() && *ty != Type::Str {
                        self.error(
                            expression,
                            format!("{name} conversion is not defined for {ty}"),
                        );
                    }
                }
                if name == "int" {
                    Type::Int
                } else {
                    Type::Float
                }
            }
            "abs" => {
                self.require_arity(expression, arguments.len(), 1);
                match arguments.first() {
                    Some(Type::Float) => Type::Float,
                    Some(ty) if ty.is_numeric() => Type::Int,
                    Some(ty) => {
                        self.error(expression, format!("abs is not defined for {ty}"));
                        Type::None
                    }
                    None => Type::None,
                }
            }
            "min" | "max" => {
                if arguments.is_empty() {
                    self.error(expression, format!("{name} requires at least one argument"));
                    Type::None
                } else if arguments.len() == 1 {
                    arguments[0].iterable_element().unwrap_or_else(|| {
                        self.error(expression, format!("{name} requires an iterable"));
                        Type::None
                    })
                } else {
                    let first = &arguments[0];
                    for (argument, actual) in call.args.iter().zip(&arguments) {
                        self.require(argument, first, actual);
                    }
                    first.clone()
                }
            }
            "sum" => {
                self.require_arity(expression, arguments.len(), 1);
                match arguments.first().and_then(Type::iterable_element) {
                    Some(Type::Float) => Type::Float,
                    Some(ty) if ty.is_numeric() => Type::Int,
                    _ => {
                        self.error(expression, "sum requires a numeric iterable");
                        Type::None
                    }
                }
            }
            "list" | "set" => {
                if arguments.len() > 1 {
                    self.error(expression, format!("{name} accepts at most one argument"));
                }
                let context = match expected {
                    Some(Type::List(item)) if name == "list" => Some((**item).clone()),
                    Some(Type::Set(item)) if name == "set" => Some((**item).clone()),
                    _ => None,
                };
                let item = arguments
                    .first()
                    .and_then(Type::iterable_element)
                    .or(context)
                    .unwrap_or_else(|| {
                        self.error(
                            expression,
                            format!("{name} requires an iterable or explicit type context"),
                        );
                        Type::None
                    });
                if name == "set" && !item.is_hashable() {
                    self.error(
                        expression,
                        format!("set element type {item} is not hashable"),
                    );
                }
                if name == "list" {
                    Type::List(Box::new(item))
                } else {
                    Type::Set(Box::new(item))
                }
            }
            "dict" => {
                if !arguments.is_empty() {
                    self.error(
                        expression,
                        "dict construction currently accepts no positional arguments",
                    );
                }
                match expected {
                    Some(Type::Dict(key, value)) => Type::Dict(key.clone(), value.clone()),
                    _ => {
                        self.error(
                            expression,
                            "dict() requires an explicit key and value type context",
                        );
                        Type::None
                    }
                }
            }
            _ => unreachable!(),
        };
        Some(result)
    }

    fn require_arity(&mut self, expression: &ast::Expr, actual: usize, expected: usize) {
        if actual != expected {
            self.error(
                expression,
                format!("expected {expected} argument(s), found {actual}"),
            );
        }
    }

    fn attribute_type(
        &mut self,
        expression: &ast::Expr,
        attribute: &ast::ExprAttribute,
        receiver: &Type,
        scope: &Scope,
    ) -> Type {
        self.exception_attribute_types
            .entry("obj".into())
            .or_default()
            .insert(receiver.clone());
        if *receiver == Type::ErrorType {
            if let ast::Expr::Name(owner) = &*attribute.value {
                if let Some(info) = self.exception_classes.get(owner.id.as_str()) {
                    let field = info.fields.contains_key(attribute.attr.as_str());
                    let method = info.methods.contains_key(attribute.attr.as_str());
                    if field {
                        self.error(expression,"exception class field access is not implemented; use an instance field");
                        return Type::None;
                    }
                    if method {
                        self.error(expression,"first-class unbound and static exception method values are not implemented; direct method calls are supported");
                        return Type::None;
                    }
                }
            }
        }
        if let Some(ty) = self.exception_attribute_type(attribute, receiver) {
            return ty;
        }
        if let Type::Native { name, .. } = receiver {
            if let Some(function) = self
                .sdk
                .types
                .get(name)
                .and_then(|native| native.methods.get(attribute.attr.as_str()))
            {
                return Type::Function(
                    function
                        .signature
                        .parameters
                        .iter()
                        .map(|(_, ty)| ty.clone())
                        .collect(),
                    Box::new(function.signature.return_type.clone()),
                );
            }
            self.error(
                expression,
                format!(
                    "native type {name} has no declared method '{}'",
                    attribute.attr
                ),
            );
            return Type::None;
        }
        if attribute.attr.as_str() == "__name__"
            && matches!(receiver, Type::ClassObject(_) | Type::ErrorType)
        {
            return Type::Str;
        }
        if let Type::Class(name) | Type::ClassObject(name) = receiver {
            if let Some(class) = self.classes.get(name) {
                if let Some(property) = class.properties.get(attribute.attr.as_str()) {
                    if matches!(receiver, Type::ClassObject(_)) {
                        self.error(
                            expression,
                            "class property descriptor values are not implemented",
                        );
                        return Type::None;
                    }
                    return property.getter.signature.return_type.clone();
                }
                if let Some(field) = class.fields.get(attribute.attr.as_str()).cloned() {
                    if scope.initializing_class.is_some()
                        && matches!(&*attribute.value, ast::Expr::Name(name) if scope.receiver_name.as_deref() == Some(name.id.as_str()))
                        && !scope.initialized_fields.contains(attribute.attr.as_str())
                    {
                        self.error(
                            expression,
                            format!(
                                "field '{}' may be read before initialization",
                                attribute.attr
                            ),
                        );
                    }
                    return field;
                }
                if let Some(method) = class.methods.get(attribute.attr.as_str()) {
                    let skip = match method.kind {
                        MethodKind::Instance => usize::from(matches!(receiver, Type::Class(_))),
                        MethodKind::Static => 0,
                        MethodKind::Class => 1,
                    };
                    return Type::Function(
                        method
                            .signature
                            .parameters
                            .iter()
                            .skip(skip)
                            .map(|(_, ty)| ty.clone())
                            .collect(),
                        Box::new(method_result(method)),
                    );
                }
            }
            self.error(
                expression,
                format!(
                    "class '{name}' has no declared attribute '{}'",
                    attribute.attr
                ),
            );
            return Type::None;
        }
        if receiver.is_exception() && attribute.attr.as_str() == "message" {
            return Type::Str;
        }
        self.method_type(expression, receiver, attribute.attr.as_str())
    }

    fn class_constructor_call(
        &mut self,
        name: &str,
        call: &ast::ExprCall,
        expression: &ast::Expr,
        scope: &mut Scope,
    ) -> Type {
        self.remember(&call.func, Type::ClassObject(name.to_owned()));
        if let Some(initializer) = self.classes[name].methods.get("__init__").cloned() {
            let slot = format!("{}::__init__", initializer.owner);
            self.check_arguments(
                call,
                &initializer.signature.parameters[1..],
                scope,
                Some(&slot),
            );
        } else if call
            .args
            .iter()
            .any(|argument| matches!(argument, ast::Expr::Starred(_)))
            || call.keywords.iter().any(|keyword| keyword.arg.is_none())
        {
            self.check_shaped_arguments(call, &[], scope, name, &CallLayout::default());
        } else {
            self.require_arity(expression, call.args.len() + call.keywords.len(), 0);
            for argument in &call.args {
                self.expression(argument, scope, None);
            }
            for argument in &call.keywords {
                self.expression(&argument.value, scope, None);
            }
        }
        Type::Class(name.to_owned())
    }

    fn class_method_call(
        &mut self,
        receiver: &Type,
        name: &str,
        call: &ast::ExprCall,
        expression: &ast::Expr,
        scope: &mut Scope,
    ) -> Option<Type> {
        let (class_name, bound) = match receiver {
            Type::Class(name) => (name, true),
            Type::ClassObject(name) => (name, false),
            _ => return None,
        };
        let is_super = !scope.declared.contains_key("super")
            && matches!(&*call.func, ast::Expr::Attribute(attribute)
            if matches!(&*attribute.value, ast::Expr::Call(super_call)
                if matches!(&*super_call.func, ast::Expr::Name(name) if name.id.as_str() == "super")));
        let selected =
            if is_super {
                scope
                    .current_class
                    .as_ref()
                    .and_then(|owner| self.classes.get(owner))
                    .and_then(|class| {
                        class.mro.iter().skip(1).find_map(|ancestor| {
                            self.classes[ancestor].own_methods.get(name).cloned()
                        })
                    })
            } else {
                self.classes
                    .get(class_name)
                    .and_then(|class| class.methods.get(name))
                    .cloned()
            };
        let Some(method) = selected else {
            if is_super && name == "__init__" {
                self.require_arity(expression, call.args.len() + call.keywords.len(), 0);
                self.remember(&call.func, Type::Function(Vec::new(), Box::new(Type::None)));
                return Some(Type::None);
            }
            self.error(
                expression,
                format!("class '{class_name}' has no method '{name}'"),
            );
            return Some(Type::None);
        };
        let skip = match method.kind {
            MethodKind::Instance => usize::from(bound),
            MethodKind::Static => 0,
            MethodKind::Class => 1,
        };
        let parameters = &method.signature.parameters[skip..];
        self.remember(
            &call.func,
            Type::Function(
                parameters.iter().map(|(_, ty)| ty.clone()).collect(),
                Box::new(method_result(&method)),
            ),
        );
        let slot = format!("{}::{}", method.owner, method.name);
        self.check_arguments(call, parameters, scope, Some(&slot));
        let explicit_receiver = !bound && call.args.first().is_some_and(|argument| matches!(argument, ast::Expr::Name(name) if scope.receiver_name.as_deref() == Some(name.id.as_str())));
        if (is_super || explicit_receiver)
            && name == "__init__"
            && scope.initializing_class.is_some()
        {
            let actual = scope.initializing_class.as_ref().unwrap();
            let order = &self.classes[actual].mro;
            let mut initializer = method.clone();
            loop {
                scope
                    .initialized_fields
                    .extend(self.classes[&initializer.owner].fields.keys().cloned());
                if !initializer.initializes_super {
                    break;
                }
                let Some(position) = order.iter().position(|owner| owner == &initializer.owner)
                else {
                    break;
                };
                let next = order
                    .iter()
                    .skip(position + 1)
                    .find_map(|owner| self.classes[owner].own_methods.get("__init__").cloned());
                let Some(next) = next else {
                    break;
                };
                initializer = next;
            }
        }
        Some(method_result(&method))
    }

    fn note_unicode_error(&mut self, object: Type) {
        self.exception_argument_types
            .extend([Type::Str, object.clone(), Type::Int]);
        for (field, ty) in [
            ("encoding", Type::Str),
            ("object", object),
            ("start", Type::Int),
            ("end", Type::Int),
            ("reason", Type::Str),
        ] {
            self.exception_attribute_types
                .entry(field.into())
                .or_default()
                .insert(ty);
        }
    }

    fn method_type(&mut self, expression: &ast::Expr, receiver: &Type, name: &str) -> Type {
        if *receiver == Type::Bytes && name == "decode" {
            self.note_unicode_error(Type::Bytes);
        }
        let signature = match (receiver, name) {
            (Type::List(item), "append") => Some((vec![(**item).clone()], Type::None)),
            (Type::List(item), "count" | "index") => Some((vec![(**item).clone()], Type::Int)),
            (Type::List(item), "pop") => Some((Vec::new(), (**item).clone())),
            (Type::List(_), "clear") => Some((Vec::new(), Type::None)),
            (Type::List(item), "copy") => Some((Vec::new(), Type::List(item.clone()))),
            (Type::Set(item), "add" | "discard" | "remove") => {
                Some((vec![(**item).clone()], Type::None))
            }
            (Type::Set(_), "clear") => Some((Vec::new(), Type::None)),
            (Type::Dict(key, _), "pop") => Some((
                vec![(**key).clone()],
                match receiver {
                    Type::Dict(_, value) => (**value).clone(),
                    _ => Type::None,
                },
            )),
            (Type::Dict(key, value), "get") => Some((
                vec![(**key).clone()],
                Type::union([(**value).clone(), Type::None]),
            )),
            (Type::Dict(_, _), "clear") => Some((Vec::new(), Type::None)),
            (Type::Dict(key, _), "keys") => {
                Some((Vec::new(), Type::DictView(DictViewKind::Keys, key.clone())))
            }
            (Type::Dict(_, value), "values") => Some((
                Vec::new(),
                Type::DictView(DictViewKind::Values, value.clone()),
            )),
            (Type::Dict(key, value), "items") => Some((
                Vec::new(),
                Type::DictView(
                    DictViewKind::Items,
                    Box::new(Type::Tuple(vec![*key.clone(), *value.clone()])),
                ),
            )),
            (Type::Str, "upper" | "lower" | "strip") => Some((Vec::new(), Type::Str)),
            (Type::Str, "startswith" | "endswith") => Some((vec![Type::Str], Type::Bool)),
            (Type::Str, "split") => Some((Vec::new(), Type::List(Box::new(Type::Str)))),
            (Type::Str, "encode") => Some((Vec::new(), Type::Bytes)),
            (Type::Bytes, "decode") => Some((Vec::new(), Type::Str)),
            _ => None,
        };
        if let Some((parameters, result)) = signature {
            Type::Function(parameters, Box::new(result))
        } else {
            self.error(
                expression,
                format!("{receiver} has no supported method '{name}'"),
            );
            Type::None
        }
    }

    fn method_call(
        &mut self,
        receiver: &Type,
        name: &str,
        call: &ast::ExprCall,
        expression: &ast::Expr,
        scope: &mut Scope,
    ) -> Type {
        if let Some(returned) = self.exception_method_call(receiver, name, call, expression, scope)
        {
            return returned;
        }
        if let Some(returned) = self.sdk_method_call(receiver, name, call, scope) {
            return returned;
        }
        if let Some(returned) = self.generator_method_type(receiver, name, call, expression, scope)
        {
            return returned;
        }
        if let Some(returned) = self.thread_method_type(receiver, name, call, expression, scope) {
            return returned;
        }
        if let Some(returned) = self.task_method_type(receiver, name, call, expression, scope) {
            return returned;
        }
        if let Some(result) = self.class_method_call(receiver, name, call, expression, scope) {
            return result;
        }
        if matches!(
            (receiver, name),
            (Type::Str, "encode") | (Type::Bytes, "decode")
        ) {
            if *receiver == Type::Bytes {
                self.note_unicode_error(Type::Bytes);
            }
            if !call.keywords.is_empty() || call.args.len() > 2 {
                self.error(expression, "encode/decode currently accept at most two positional literal arguments: UTF-8 encoding and strict errors");
            }
            for (index, argument) in call.args.iter().enumerate() {
                let actual = self.expression(argument, scope, Some(&Type::Str));
                self.require(argument, &Type::Str, &actual);
                let supported = match argument {
                    ast::Expr::Constant(value) => match &value.value {
                        ast::Constant::Str(value) if index == 0 => matches!(
                            value
                                .to_ascii_lowercase()
                                .replace(['-', '_', ' '], "")
                                .as_str(),
                            "utf8" | "u8" | "utf"
                        ),
                        ast::Constant::Str(value) if index == 1 => value == "strict",
                        _ => false,
                    },
                    _ => false,
                };
                if !supported {
                    self.error(argument, "encode/decode currently support only literal UTF-8 encoding and strict errors");
                }
            }
            let result = if *receiver == Type::Str {
                Type::Bytes
            } else {
                Type::Str
            };
            self.remember(
                &call.func,
                Type::Function(vec![Type::Str; call.args.len()], Box::new(result.clone())),
            );
            return result;
        }
        if !call.keywords.is_empty() {
            self.error(
                expression,
                "container methods currently require positional arguments",
            );
        }
        match (receiver, name) {
            (Type::List(item), "count" | "index") => {
                if call.args.len() != 1 {
                    self.error(expression,if name=="index"{"list.index requires exactly one needle; start/stop bounds are not supported"}else{"list.count requires exactly one needle"});
                }
                for argument in &call.args {
                    let actual = self.expression(argument, scope, Some(item));
                    self.require(argument, item, &actual);
                }
                self.remember(
                    &call.func,
                    Type::Function(vec![(**item).clone()], Box::new(Type::Int)),
                );
                return Type::Int;
            }
            (Type::List(item), "pop") => {
                if call.args.len() > 1 {
                    self.error(expression, "list.pop accepts at most one index");
                }
                for argument in &call.args {
                    let actual = self.expression(argument, scope, Some(&Type::Int));
                    self.require(argument, &Type::Int, &actual);
                }
                self.remember(&call.func, Type::Function(vec![Type::Int], item.clone()));
                return (**item).clone();
            }
            (Type::Dict(key, value), "get") => {
                if !(1..=2).contains(&call.args.len()) {
                    self.error(expression, "dict.get requires a key and optional default");
                }
                if let Some(argument) = call.args.first() {
                    let actual = self.expression(argument, scope, Some(key));
                    self.require(argument, key, &actual);
                }
                let default = call
                    .args
                    .get(1)
                    .map(|argument| self.expression(argument, scope, None))
                    .unwrap_or(Type::None);
                let result = Type::union([(**value).clone(), default]);
                self.remember(
                    &call.func,
                    Type::Function(vec![(**key).clone()], Box::new(result.clone())),
                );
                return result;
            }
            (Type::List(item), "extend") => {
                self.require_arity(expression, call.args.len(), 1);
                for argument in &call.args {
                    let actual = self.expression(argument, scope, None);
                    if let Some(element) = actual.iterable_element() {
                        self.require(argument, item, &element);
                    } else {
                        self.error(argument, "list.extend requires an iterable");
                    }
                }
                self.remember(
                    &call.func,
                    Type::Function(vec![receiver.clone()], Box::new(Type::None)),
                );
                return Type::None;
            }
            _ => {}
        }
        let method = self.method_type(&call.func, receiver, name);
        self.remember(&call.func, method.clone());
        if let Type::Function(parameters, result) = method {
            let parameters = parameters
                .into_iter()
                .enumerate()
                .map(|(index, ty)| (format!("arg{index}"), ty))
                .collect::<Vec<_>>();
            self.check_arguments(call, &parameters, scope, None);
            *result
        } else {
            for argument in &call.args {
                self.expression(argument, scope, None);
            }
            Type::None
        }
    }

    fn comprehensions(&mut self, generators: &[ast::Comprehension], scope: &mut Scope) {
        for generator in generators {
            if generator.is_async {
                self.error(&generator.iter, "async comprehensions are not implemented");
            }
            let iterable = self.expression(&generator.iter, scope, None);
            if let Some(item) = iterable.iterable_element() {
                self.assign(&generator.target, &item, scope);
            } else {
                self.error(&generator.iter, format!("{iterable} cannot be iterated"));
            }
            for condition in &generator.ifs {
                self.expression(condition, scope, None);
            }
        }
    }

    fn narrow_condition(
        &mut self,
        condition: &ast::Expr,
        when_true: &mut Scope,
        when_false: &mut Scope,
    ) {
        if let ast::Expr::UnaryOp(operation) = condition {
            if operation.op == ast::UnaryOp::Not {
                self.narrow_condition(&operation.operand, when_false, when_true);
                return;
            }
        }
        let narrowing = match condition {
            ast::Expr::Call(call)
                if matches!(&*call.func, ast::Expr::Name(name) if name.id.as_str() == "isinstance")
                    && call.args.len() == 2 =>
            {
                match &call.args[0] {
                    ast::Expr::Name(name) => {
                        Some((name.id.to_string(), self.plain_annotation(&call.args[1]), true))
                    }
                    _ => None,
                }
            }
            ast::Expr::Compare(comparison)
                if comparison.ops.len() == 1
                    && matches!(&comparison.comparators[0], ast::Expr::Constant(value) if matches!(value.value, ast::Constant::None)) =>
            {
                match (&*comparison.left, comparison.ops[0]) {
                    (ast::Expr::Name(name), ast::CmpOp::Is) => {
                        Some((name.id.to_string(), Type::None, true))
                    }
                    (ast::Expr::Name(name), ast::CmpOp::IsNot) => {
                        Some((name.id.to_string(), Type::None, false))
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        if let Some((name, selected, positive)) = narrowing {
            let Some(current) = when_true.current.get(&name).cloned() else {
                return;
            };
            let alternatives = match current {
                Type::Union(alternatives) => alternatives,
                other => vec![other],
            };
            let matching = alternatives
                .iter()
                .filter_map(|ty| {
                    if self.accepts(&selected, ty) {
                        Some(ty.clone())
                    } else if self.accepts(ty, &selected) {
                        Some(selected.clone())
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>();
            let remaining = alternatives
                .iter()
                .filter(|ty| !self.accepts(&selected, ty))
                .cloned()
                .collect::<Vec<_>>();
            let (positive_scope, negative_scope) = if positive {
                (when_true, when_false)
            } else {
                (when_false, when_true)
            };
            if !matching.is_empty() {
                positive_scope
                    .current
                    .insert(name.clone(), Type::union(matching));
            }
            if !remaining.is_empty() {
                negative_scope.current.insert(name, Type::union(remaining));
            }
        }
    }
}

fn integer_constant(expression: &ast::Expr) -> Option<i64> {
    match expression {
        ast::Expr::Constant(value) => match &value.value {
            ast::Constant::Int(value) => value.to_string().parse().ok(),
            _ => None,
        },
        ast::Expr::UnaryOp(value) if value.op == ast::UnaryOp::USub => {
            if let ast::Expr::Constant(constant) = &*value.operand {
                if let ast::Constant::Int(integer) = &constant.value {
                    return format!("-{integer}").parse().ok();
                }
            }
            integer_constant(&value.operand)?.checked_neg()
        }
        _ => None,
    }
}

pub fn is_exception_type_name(name: &str) -> bool {
    matches!(
        name,
        "Exception"
            | "BaseException"
            | "ArithmeticError"
            | "LookupError"
            | "OverflowError"
            | "ZeroDivisionError"
            | "IndexError"
            | "KeyError"
            | "ValueError"
            | "UnicodeError"
            | "UnicodeDecodeError"
            | "UnicodeEncodeError"
            | "TypeError"
            | "RuntimeError"
            | "IOError"
            | "OSError"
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
            | "AssertionError"
            | "StopIteration"
            | "StopAsyncIteration"
            | "AttributeError"
            | "CancelledError"
            | "GeneratorExit"
            | "NameError"
            | "UnboundLocalError"
            | "ImportError"
            | "EOFError"
    )
}

fn collect_local_names(statements: &[ast::Stmt], names: &mut BTreeSet<String>) {
    fn target_names(target: &ast::Expr, names: &mut BTreeSet<String>) {
        match target {
            ast::Expr::Name(name) => {
                names.insert(name.id.to_string());
            }
            ast::Expr::Tuple(tuple) => {
                for item in &tuple.elts {
                    target_names(item, names);
                }
            }
            ast::Expr::List(list) => {
                for item in &list.elts {
                    target_names(item, names);
                }
            }
            _ => {}
        }
    }
    for statement in statements {
        match statement {
            ast::Stmt::FunctionDef(function) => {
                names.insert(function.name.to_string());
            }
            ast::Stmt::AsyncFunctionDef(function) => {
                names.insert(function.name.to_string());
            }
            ast::Stmt::AnnAssign(assignment) => target_names(&assignment.target, names),
            ast::Stmt::Assign(assignment) => {
                for target in &assignment.targets {
                    target_names(target, names);
                }
            }
            ast::Stmt::AugAssign(assignment) => target_names(&assignment.target, names),
            ast::Stmt::If(conditional) => {
                collect_local_names(&conditional.body, names);
                collect_local_names(&conditional.orelse, names);
            }
            ast::Stmt::While(repeated) => {
                collect_local_names(&repeated.body, names);
                collect_local_names(&repeated.orelse, names);
            }
            ast::Stmt::For(repeated) => {
                target_names(&repeated.target, names);
                collect_local_names(&repeated.body, names);
                collect_local_names(&repeated.orelse, names);
            }
            ast::Stmt::AsyncFor(repeated) => {
                target_names(&repeated.target, names);
                collect_local_names(&repeated.body, names);
                collect_local_names(&repeated.orelse, names);
            }
            ast::Stmt::With(with) => {
                for item in &with.items {
                    if let Some(target) = &item.optional_vars {
                        target_names(target, names);
                    }
                }
                collect_local_names(&with.body, names);
            }
            ast::Stmt::AsyncWith(with) => {
                for item in &with.items {
                    if let Some(target) = &item.optional_vars {
                        target_names(target, names);
                    }
                }
                collect_local_names(&with.body, names);
            }
            ast::Stmt::Try(attempt) => {
                collect_local_names(&attempt.body, names);
                collect_local_names(&attempt.orelse, names);
                collect_local_names(&attempt.finalbody, names);
                for handler in &attempt.handlers {
                    let ast::ExceptHandler::ExceptHandler(handler) = handler;
                    if let Some(name) = &handler.name {
                        names.insert(name.to_string());
                    }
                    collect_local_names(&handler.body, names);
                }
            }
            _ => {}
        }
    }
}

fn collect_global_names(statements: &[ast::Stmt], names: &mut BTreeSet<String>) {
    for statement in statements {
        match statement {
            ast::Stmt::Global(global) => names.extend(global.names.iter().map(ToString::to_string)),
            ast::Stmt::If(conditional) => {
                collect_global_names(&conditional.body, names);
                collect_global_names(&conditional.orelse, names);
            }
            ast::Stmt::While(repeated) => {
                collect_global_names(&repeated.body, names);
                collect_global_names(&repeated.orelse, names);
            }
            ast::Stmt::For(repeated) => {
                collect_global_names(&repeated.body, names);
                collect_global_names(&repeated.orelse, names);
            }
            ast::Stmt::AsyncFor(repeated) => {
                collect_global_names(&repeated.body, names);
                collect_global_names(&repeated.orelse, names);
            }
            ast::Stmt::With(with) => collect_global_names(&with.body, names),
            ast::Stmt::AsyncWith(with) => collect_global_names(&with.body, names),
            ast::Stmt::Try(attempt) => {
                collect_global_names(&attempt.body, names);
                collect_global_names(&attempt.orelse, names);
                collect_global_names(&attempt.finalbody, names);
                for handler in &attempt.handlers {
                    let ast::ExceptHandler::ExceptHandler(handler) = handler;
                    collect_global_names(&handler.body, names);
                }
            }
            _ => {}
        }
    }
}

fn instance_field_declarations<'a>(
    statements: &'a [ast::Stmt],
    receiver: &str,
    fields: &mut Vec<&'a ast::StmtAnnAssign>,
) {
    for statement in statements {
        match statement {
            ast::Stmt::AnnAssign(field)
                if matches!(&*field.target, ast::Expr::Attribute(attribute)
                if matches!(&*attribute.value, ast::Expr::Name(name) if name.id.as_str() == receiver)) =>
            {
                fields.push(field)
            }
            ast::Stmt::If(conditional) => {
                instance_field_declarations(&conditional.body, receiver, fields);
                instance_field_declarations(&conditional.orelse, receiver, fields);
            }
            ast::Stmt::While(repeated) => {
                instance_field_declarations(&repeated.body, receiver, fields);
                instance_field_declarations(&repeated.orelse, receiver, fields);
            }
            ast::Stmt::For(repeated) => {
                instance_field_declarations(&repeated.body, receiver, fields);
                instance_field_declarations(&repeated.orelse, receiver, fields);
            }
            ast::Stmt::AsyncFor(repeated) => {
                instance_field_declarations(&repeated.body, receiver, fields);
                instance_field_declarations(&repeated.orelse, receiver, fields);
            }
            ast::Stmt::Try(attempt) => {
                instance_field_declarations(&attempt.body, receiver, fields);
                instance_field_declarations(&attempt.orelse, receiver, fields);
                instance_field_declarations(&attempt.finalbody, receiver, fields);
                for handler in &attempt.handlers {
                    let ast::ExceptHandler::ExceptHandler(handler) = handler;
                    instance_field_declarations(&handler.body, receiver, fields);
                }
            }
            ast::Stmt::With(with) => instance_field_declarations(&with.body, receiver, fields),
            ast::Stmt::AsyncWith(with) => instance_field_declarations(&with.body, receiver, fields),
            _ => {}
        }
    }
}

fn guarantees_super_initializer(statements: &[ast::Stmt]) -> bool {
    fn super_call(expression: &ast::Expr) -> bool {
        matches!(expression, ast::Expr::Call(call)
            if matches!(&*call.func, ast::Expr::Attribute(attribute)
                if attribute.attr.as_str() == "__init__"
                    && matches!(&*attribute.value, ast::Expr::Call(receiver)
                        if matches!(&*receiver.func, ast::Expr::Name(name) if name.id.as_str() == "super"))))
    }
    for statement in statements {
        match statement {
            ast::Stmt::Expr(expression) if super_call(&expression.value) => return true,
            ast::Stmt::AnnAssign(assignment)
                if assignment
                    .value
                    .as_ref()
                    .is_some_and(|value| super_call(value)) =>
            {
                return true;
            }
            ast::Stmt::Assign(assignment) if super_call(&assignment.value) => return true,
            ast::Stmt::If(conditional)
                if guarantees_super_initializer(&conditional.body)
                    && guarantees_super_initializer(&conditional.orelse) =>
            {
                return true;
            }
            ast::Stmt::Try(attempt) if guarantees_super_initializer(&attempt.finalbody) => {
                return true;
            }
            ast::Stmt::Return(returned) => {
                return returned
                    .value
                    .as_ref()
                    .is_some_and(|value| super_call(value));
            }
            ast::Stmt::Raise(_) => return false,
            _ => {}
        }
    }
    false
}

fn method_result(method: &MethodInfo) -> Type {
    if method.is_async {
        Type::Coroutine(Box::new(method.signature.return_type.clone()))
    } else {
        method.signature.return_type.clone()
    }
}

fn normalize_async_method(function: &ast::StmtAsyncFunctionDef) -> ast::StmtFunctionDef {
    ast::StmtFunctionDef {
        range: function.range,
        name: function.name.clone(),
        args: function.args.clone(),
        body: function.body.clone(),
        decorator_list: function.decorator_list.clone(),
        returns: function.returns.clone(),
        type_comment: function.type_comment.clone(),
        type_params: function.type_params.clone(),
    }
}
