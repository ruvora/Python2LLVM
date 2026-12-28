//! Versioned interfaces for Rust crates linked with the compiler's pinned toolchain.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rustpython_parser::{Parse, ast};
use serde_json::Value;

use crate::frontend::Signature;
use crate::types::Type;

pub const TOOLCHAIN: &str = crate::platform::TOOLCHAIN;

#[derive(Clone, Debug, Default)]
pub struct Registry {
    pub functions: BTreeMap<String, FunctionInfo>,
    pub types: BTreeMap<String, NativeTypeInfo>,
    pub crates: BTreeMap<String, CrateInfo>,
    pub modules: BTreeMap<String, ModuleInfo>,
}

#[derive(Clone, Debug)]
pub struct CrateInfo {
    pub name: String,
    pub package: String,
    pub manifest: PathBuf,
}

#[derive(Clone, Debug)]
pub struct ModuleInfo {
    pub name: String,
    pub crate_name: String,
    pub stub: PathBuf,
    pub symbols: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallbackKind {
    Local,
    Thread,
}

#[derive(Clone, Debug)]
pub struct ParameterInfo {
    pub name: String,
    pub ty: Type,
    pub callback: Option<CallbackKind>,
    pub retention: String,
}

#[derive(Clone, Debug)]
pub struct FunctionInfo {
    pub python_name: String,
    pub rust_path: String,
    pub signature: Signature,
    pub parameters: Vec<ParameterInfo>,
    pub fallible: bool,
    pub thread: String,
}

#[derive(Clone, Debug)]
pub struct NativeTypeInfo {
    pub python_name: String,
    pub rust_path: String,
    pub send: bool,
    pub sync: bool,
    pub ownership: String,
    pub representation: String,
    pub clone: String,
    pub constructor: Option<FunctionInfo>,
    pub methods: BTreeMap<String, FunctionInfo>,
}

impl NativeTypeInfo {
    pub fn ty(&self) -> Type {
        Type::Native {
            name: self.python_name.clone(),
            rust_path: self.rust_path.clone(),
            send: self.send,
        }
    }
}

impl Registry {
    pub fn load_project(root: &Path) -> Result<Self, String> {
        let manifest = root.join("pyrustc-sdk.json");
        if manifest.is_file() {
            Self::from_manifest(&manifest)
        } else {
            Ok(Self::default())
        }
    }

    pub fn type_for_symbol(&self, symbol: &str) -> Option<&NativeTypeInfo> {
        self.modules.values().find_map(|module| {
            module.symbols.iter().find_map(|(name, canonical)| {
                (canonical == symbol)
                    .then(|| self.types.get(&format!("{}.{name}", module.name)))
                    .flatten()
            })
        })
    }

    pub fn symbol(&self, module: &str, member: &str) -> Option<&str> {
        self.modules
            .get(module)?
            .symbols
            .get(member)
            .map(String::as_str)
    }

    pub fn from_manifest(path: &Path) -> Result<Self, String> {
        let source = std::fs::read_to_string(path)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let manifest: Value = serde_json::from_str(&source)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        if manifest.get("schema").and_then(Value::as_u64) != Some(1) {
            return Err("SDK schema must be version 1".into());
        }
        if !crate::platform::compatible_toolchain(string(&manifest, "toolchain")?) {
            return Err(format!(
                "SDK requires the same pinned toolchain: {TOOLCHAIN} or {}",
                crate::platform::host_toolchain()
            ));
        }
        let root = path.parent().unwrap_or(Path::new("."));
        let mut registry = Self::default();
        for item in array(&manifest, "crates")? {
            let name = string(item, "name")?.to_owned();
            identifier(&name)?;
            let package = string(item, "package")?.to_owned();
            let manifest = resolve_file(root, string(item, "manifest")?, "toml")?;
            if registry
                .crates
                .insert(
                    name.clone(),
                    CrateInfo {
                        name,
                        package,
                        manifest,
                    },
                )
                .is_some()
            {
                return Err("duplicate SDK crate".into());
            }
        }
        for module in array(&manifest, "modules")? {
            let name = string(module, "name")?.to_owned();
            for component in name.split('.') {
                identifier(component)?;
            }
            let crate_name = string(module, "crate")?.to_owned();
            let crate_info = registry
                .crates
                .get(&crate_name)
                .ok_or_else(|| format!("SDK module {name} refers to an undeclared crate"))?;
            let stub = resolve_file(root, string(module, "stub")?, "pyi")?;
            if !stub.starts_with(crate_info.manifest.parent().unwrap()) {
                return Err(format!(
                    "SDK interface {} is outside its declared crate package",
                    stub.display()
                ));
            }
            if registry.modules.contains_key(&name) {
                return Err(format!("duplicate SDK module {name}"));
            }
            let mut symbols = BTreeMap::new();
            for native in array(module, "types")? {
                let short = string(native, "name")?;
                identifier(short)?;
                let python_name = format!("{name}.{short}");
                let rust_path = checked_rust_path(string(native, "rust")?, &crate_name)?;
                let ownership = string(native, "ownership")?.to_owned();
                let representation = string(native, "representation")?.to_owned();
                let clone = string(native, "clone")?.to_owned();
                if ownership != "rust" || representation != "shared_handle" || clone != "shared" {
                    return Err(format!(
                        "SDK type {python_name} requires Rust-owned shared_handle representation and shared cloning"
                    ));
                }
                let send = boolean(native, "send")?;
                let sync = boolean(native, "sync")?;
                if send && !sync {
                    return Err(format!(
                        "SDK shared handle {python_name} must be Sync when declared Send"
                    ));
                }
                if registry
                    .types
                    .insert(
                        python_name.clone(),
                        NativeTypeInfo {
                            python_name: python_name.clone(),
                            rust_path,
                            send,
                            sync,
                            ownership,
                            representation,
                            clone,
                            constructor: None,
                            methods: BTreeMap::new(),
                        },
                    )
                    .is_some()
                {
                    return Err(format!("duplicate SDK type {python_name}"));
                }
                if symbols
                    .insert(short.to_owned(), canonical_symbol(&name, short))
                    .is_some()
                {
                    return Err(format!("duplicate SDK export {python_name}"));
                }
            }
            for function in array(module, "functions")? {
                let short = string(function, "name")?;
                identifier(short)?;
                if symbols
                    .insert(short.to_owned(), canonical_symbol(&name, short))
                    .is_some()
                {
                    return Err(format!("duplicate SDK export {name}.{short}"));
                }
            }
            registry.modules.insert(
                name.clone(),
                ModuleInfo {
                    name,
                    crate_name,
                    stub,
                    symbols,
                },
            );
        }
        let mut canonical_names = std::collections::BTreeSet::new();
        for module in registry.modules.values() {
            for symbol in module.symbols.values() {
                if !canonical_names.insert(symbol) {
                    return Err(format!(
                        "SDK modules produce a conflicting native symbol {symbol}"
                    ));
                }
            }
        }
        for module in array(&manifest, "modules")? {
            let name = string(module, "name")?;
            let crate_name = string(module, "crate")?;
            for function in array(module, "functions")? {
                let short = string(function, "name")?;
                let info = registry.read_function(
                    function,
                    name,
                    crate_name,
                    &format!("{name}.{short}"),
                    None,
                )?;
                registry
                    .functions
                    .insert(canonical_symbol(name, short), info);
            }
            for native in array(module, "types")? {
                let short = string(native, "name")?;
                let key = format!("{name}.{short}");
                let result = registry.types[&key].ty();
                let constructor = native
                    .get("constructor")
                    .filter(|value| !value.is_null())
                    .map(|constructor| {
                        registry.read_function(constructor, name, crate_name, &key, Some(result))
                    })
                    .transpose()?;
                let mut methods = BTreeMap::new();
                for method in array(native, "methods")? {
                    let method_name = string(method, "name")?;
                    identifier(method_name)?;
                    let info = registry.read_function(
                        method,
                        name,
                        crate_name,
                        &format!("{key}.{method_name}"),
                        None,
                    )?;
                    if methods.insert(method_name.to_owned(), info).is_some() {
                        return Err(format!("duplicate SDK method {key}.{method_name}"));
                    }
                }
                let native = registry.types.get_mut(&key).unwrap();
                native.constructor = constructor;
                native.methods = methods;
            }
        }
        for module in registry.modules.values() {
            registry.validate_stub(module)?;
        }
        Ok(registry)
    }

    fn read_function(
        &self,
        value: &Value,
        module: &str,
        crate_name: &str,
        python_name: &str,
        forced_result: Option<Type>,
    ) -> Result<FunctionInfo, String> {
        let rust_path = checked_rust_path(string(value, "rust")?, crate_name)?;
        let mut parameters = Vec::new();
        for parameter in array(value, "parameters")? {
            let name = string(parameter, "name")?.to_owned();
            identifier(&name)?;
            if parameters
                .iter()
                .any(|parameter: &ParameterInfo| parameter.name == name)
            {
                return Err(format!("duplicate SDK parameter {python_name}.{name}"));
            }
            let ty = self.parse_type(string(parameter, "type")?, module)?;
            let retention = string(parameter, "retention")?.to_owned();
            if !matches!(retention.as_str(), "call" | "retain") {
                return Err(format!(
                    "invalid SDK retention contract for {python_name}.{name}"
                ));
            }
            let callback = match parameter.get("callback").and_then(Value::as_str) {
                None => None,
                Some("local") => Some(CallbackKind::Local),
                Some("thread") => Some(CallbackKind::Thread),
                Some(_) => return Err("SDK callback must be local or thread".into()),
            };
            if matches!(ty, Type::Function(_, _)) != callback.is_some() {
                return Err(format!(
                    "SDK Callable parameter {python_name}.{name} requires an explicit callback contract"
                ));
            }
            if retention == "retain" && callback == Some(CallbackKind::Local) {
                return Err(
                    "retained local callbacks require an explicit environment lifetime contract"
                        .into(),
                );
            }
            parameters.push(ParameterInfo {
                name,
                ty,
                callback,
                retention,
            });
        }
        let declared_result = self.parse_type(string(value, "returns")?, module)?;
        let return_type = forced_result.unwrap_or(declared_result);
        let fallible = match string(value, "errors")? {
            "result" => true,
            "infallible" => false,
            _ => return Err("SDK errors contract must be result or infallible".into()),
        };
        let thread = string(value, "thread")?.to_owned();
        if !matches!(thread.as_str(), "local" | "send_sync") {
            return Err("SDK thread contract must be local or send_sync".into());
        }
        Ok(FunctionInfo {
            python_name: python_name.into(),
            rust_path,
            signature: Signature {
                parameters: parameters
                    .iter()
                    .map(|parameter| (parameter.name.clone(), parameter.ty.clone()))
                    .collect(),
                return_type,
            },
            parameters,
            fallible,
            thread,
        })
    }

    pub fn parse_type(&self, source: &str, module: &str) -> Result<Type, String> {
        let expression =
            ast::Expr::parse(source, "SDK annotation").map_err(|error| error.to_string())?;
        self.expression_type(&expression, module)
    }

    fn expression_type(&self, expression: &ast::Expr, module: &str) -> Result<Type, String> {
        if let Some(name) = dotted(expression) {
            return Ok(match name.as_str() {
                "int" => Type::Int,
                "float" => Type::Float,
                "bool" => Type::Bool,
                "str" => Type::Str,
                "bytes" => Type::Bytes,
                "None" => Type::None,
                "Exception" | "BaseException" => Type::Error,
                _ => self
                    .types
                    .get(&name)
                    .or_else(|| self.types.get(&format!("{module}.{name}")))
                    .map(NativeTypeInfo::ty)
                    .ok_or_else(|| format!("unknown SDK type {name}"))?,
            });
        }
        match expression {
            ast::Expr::Constant(value) if value.value == ast::Constant::None => Ok(Type::None),
            ast::Expr::BinOp(value) if value.op == ast::Operator::BitOr => Ok(Type::union([
                self.expression_type(&value.left, module)?,
                self.expression_type(&value.right, module)?,
            ])),
            ast::Expr::Subscript(value) => {
                let name = dotted(&value.value).ok_or("SDK generic type needs a static name")?;
                let arguments = match &*value.slice {
                    ast::Expr::Tuple(tuple) => tuple.elts.iter().collect::<Vec<_>>(),
                    argument => vec![argument],
                };
                if name == "Callable" && arguments.len() == 2 {
                    let ast::Expr::List(parameters) = arguments[0] else {
                        return Err("SDK Callable parameters must be an explicit list".into());
                    };
                    return Ok(Type::Function(
                        parameters
                            .elts
                            .iter()
                            .map(|parameter| self.expression_type(parameter, module))
                            .collect::<Result<_, _>>()?,
                        Box::new(self.expression_type(arguments[1], module)?),
                    ));
                }
                let arguments = arguments
                    .into_iter()
                    .map(|argument| self.expression_type(argument, module))
                    .collect::<Result<Vec<_>, _>>()?;
                match (name.as_str(), arguments.as_slice()) {
                    ("list", [item]) => Ok(Type::List(Box::new(item.clone()))),
                    ("set", [item]) => Ok(Type::Set(Box::new(item.clone()))),
                    ("dict", [key, value]) => {
                        Ok(Type::Dict(Box::new(key.clone()), Box::new(value.clone())))
                    }
                    ("tuple", items) => Ok(Type::Tuple(items.to_vec())),
                    _ => Err(format!("unsupported SDK generic type {name}")),
                }
            }
            _ => Err("SDK annotations must contain explicit native types".into()),
        }
    }

    fn validate_stub(&self, module: &ModuleInfo) -> Result<(), String> {
        let source = std::fs::read_to_string(&module.stub).map_err(|error| error.to_string())?;
        let body = ast::Suite::parse(&source, &module.stub.to_string_lossy())
            .map_err(|error| error.to_string())?;
        let mut functions = BTreeMap::new();
        let mut classes = BTreeMap::new();
        for statement in body {
            match statement {
                ast::Stmt::FunctionDef(function) => {
                    functions.insert(function.name.to_string(), function);
                }
                ast::Stmt::ClassDef(class) => {
                    classes.insert(class.name.to_string(), class);
                }
                ast::Stmt::ImportFrom(_) => {}
                _ => {
                    return Err(format!(
                        "SDK stub {} contains executable or unsupported statements",
                        module.stub.display()
                    ));
                }
            }
        }
        for (name, canonical) in &module.symbols {
            if let Some(function) = self.functions.get(canonical) {
                let declaration = functions.remove(name).ok_or_else(|| {
                    format!("SDK stub is missing function {}.{name}", module.name)
                })?;
                self.validate_signature(&declaration, function, &module.name, false, false)?;
            } else {
                let native = &self.types[&format!("{}.{name}", module.name)];
                let class = classes.remove(name).ok_or_else(|| {
                    format!("SDK stub is missing native class {}.{name}", module.name)
                })?;
                let mut methods = class
                    .body
                    .into_iter()
                    .filter_map(|statement| match statement {
                        ast::Stmt::FunctionDef(function) => {
                            Some((function.name.to_string(), function))
                        }
                        _ => None,
                    })
                    .collect::<BTreeMap<_, _>>();
                if let Some(constructor) = &native.constructor {
                    let declaration = methods
                        .remove("__init__")
                        .ok_or("SDK stub constructor is missing")?;
                    self.validate_signature(&declaration, constructor, &module.name, true, true)?;
                }
                for (name, function) in &native.methods {
                    let declaration = methods.remove(name).ok_or_else(|| {
                        format!("SDK stub method {}.{name} is missing", native.python_name)
                    })?;
                    self.validate_signature(&declaration, function, &module.name, true, false)?;
                }
                if !methods.is_empty() {
                    return Err(format!(
                        "SDK stub has undeclared methods for {}",
                        native.python_name
                    ));
                }
            }
        }
        if !functions.is_empty() || !classes.is_empty() {
            return Err(format!(
                "SDK stub {} has exports absent from metadata",
                module.stub.display()
            ));
        }
        Ok(())
    }

    fn validate_signature(
        &self,
        declaration: &ast::StmtFunctionDef,
        function: &FunctionInfo,
        module: &str,
        receiver: bool,
        constructor: bool,
    ) -> Result<(), String> {
        let parameters = declaration
            .args
            .posonlyargs
            .iter()
            .chain(&declaration.args.args)
            .skip(usize::from(receiver))
            .map(|parameter| {
                let annotation = parameter.def.annotation.as_ref().ok_or_else(|| {
                    format!("SDK input {} needs an annotation", parameter.def.arg)
                })?;
                Ok((
                    parameter.def.arg.to_string(),
                    self.expression_type(annotation, module)?,
                ))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let result = declaration
            .returns
            .as_ref()
            .ok_or("SDK stub function needs a return annotation")?;
        let result = self.expression_type(result, module)?;
        if parameters != function.signature.parameters
            || result
                != if constructor {
                    Type::None
                } else {
                    function.signature.return_type.clone()
                }
        {
            return Err(format!(
                "SDK .pyi signature disagrees with metadata for {}",
                function.python_name
            ));
        }
        if declaration.args.vararg.is_some()
            || declaration.args.kwarg.is_some()
            || !declaration.args.kwonlyargs.is_empty()
            || declaration
                .args
                .posonlyargs
                .iter()
                .chain(&declaration.args.args)
                .any(|argument| argument.default.is_some())
        {
            return Err("SDK interfaces currently require fixed, required parameters".into());
        }
        Ok(())
    }
}

pub fn canonical_symbol(module: &str, member: &str) -> String {
    format!("_pyrust_sdk_{}_{member}", module.replace('.', "_"))
}
fn string<'a>(value: &'a Value, key: &str) -> Result<&'a str, String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("SDK metadata requires string {key:?}"))
}
fn array<'a>(value: &'a Value, key: &str) -> Result<&'a Vec<Value>, String> {
    value
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("SDK metadata requires array {key:?}"))
}
fn boolean(value: &Value, key: &str) -> Result<bool, String> {
    value
        .get(key)
        .and_then(Value::as_bool)
        .ok_or_else(|| format!("SDK metadata requires bool {key:?}"))
}
fn identifier(value: &str) -> Result<(), String> {
    if value.is_empty()
        || !value.chars().enumerate().all(|(index, character)| {
            character == '_'
                || character.is_ascii_alphabetic()
                || index > 0 && character.is_ascii_digit()
        })
    {
        Err(format!("invalid SDK identifier {value:?}"))
    } else {
        Ok(())
    }
}
fn checked_rust_path(value: &str, crate_name: &str) -> Result<String, String> {
    let mut components = value.split("::");
    if components.next() != Some(crate_name) {
        return Err(format!(
            "SDK Rust path {value:?} must belong to crate {crate_name}"
        ));
    }
    for component in components {
        identifier(component)?;
    }
    Ok(value.to_owned())
}
fn resolve_file(root: &Path, value: &str, extension: &str) -> Result<PathBuf, String> {
    let file = std::fs::canonicalize(root.join(value))
        .map_err(|error| format!("SDK path {value:?}: {error}"))?;
    if file.extension().and_then(|extension| extension.to_str()) != Some(extension)
        || !file.is_file()
    {
        return Err(format!(
            "SDK path {} must be a .{extension} file",
            file.display()
        ));
    }
    Ok(file)
}
fn dotted(expression: &ast::Expr) -> Option<String> {
    match expression {
        ast::Expr::Name(name) => Some(name.id.to_string()),
        ast::Expr::Attribute(attribute) => {
            Some(format!("{}.{}", dotted(&attribute.value)?, attribute.attr))
        }
        _ => None,
    }
}
