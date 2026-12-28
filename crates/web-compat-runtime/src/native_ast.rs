//! Native AST objects and reflection for the pinned Python grammar.
//! Source parsing and dynamic code execution are separate capabilities.
use crate::modules::RegisteredModule;
use crate::*;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

mod metadata;

#[derive(Clone, Copy)]
enum FieldKind {
    Scalar(&'static str),
    Optional(&'static str),
    List(&'static str),
}

struct ClassSpec {
    name: &'static str,
    cache_key: &'static str,
    base: &'static str,
    fields: Option<&'static [(&'static str, FieldKind)]>,
    own_attributes: Option<&'static [&'static str]>,
    none_defaults: &'static [&'static str],
    doc: Option<&'static str>,
}

pub(crate) fn definition() -> RegisteredModule {
    RegisteredModule::Native {
        spec: ModuleSpec {
            name: "_ast".into(),
            filename: None,
            package: String::new(),
            search_paths: None,
        },
        code: initialize,
        provenance: ModuleProvenance::default(),
    }
}

fn initialize(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let module = environment.expect("native _ast module initializer");
    let mut classes = HashMap::with_capacity(metadata::CLASSES.len());
    let cached = heap.cached_native_class("ast.AST")?.is_some();
    let namespace = heap.dict()?;
    let _namespace = heap.root(Value::Object(namespace))?;
    for spec in metadata::CLASSES {
        let class = if cached {
            heap.cached_native_class(spec.cache_key)?.expect("initialized AST class")
        } else {
            let base = if spec.base == "object" {
                heap.builtin_type(BuiltinType::Object)?
            } else {
                classes[spec.base]
            };
            let class = heap.type_object(TypeMetadata {
                name: spec.name.into(),
                module: "ast".into(),
                bases: vec![base],
            })?;
            let _class = heap.root(Value::Object(class))?;
            heap.configure_type_slots(class, namespace)?;
            class
        };
        heap.set_attr(module, spec.name, Value::Object(class))?;
        classes.insert(spec.name, class);
    }

    if !cached {
        for spec in metadata::CLASSES {
            install_metadata(heap, &classes, spec)?;
        }
        install_methods(heap, classes["AST"], classes["Load"])?;
        for spec in metadata::CLASSES {
            heap.cache_native_class(spec.cache_key, classes[spec.name])?;
        }
    }
    for &(name, value) in metadata::FLAGS {
        heap.set_attr(module, name, Value::from(value))?;
    }
    Ok(Value::None)
}

fn install_metadata(
    heap: &Heap,
    classes: &HashMap<&str, ObjectHandle>,
    spec: &ClassSpec,
) -> RuntimeResult<()> {
    let class = classes[spec.name];
    let fields = spec.fields.unwrap_or(&[]);
    let names = heap.tuple(fields.iter().map(|(name, _)| Value::from(*name)).collect())?;
    let _names = heap.root(Value::Object(names))?;
    heap.set_attr(class, "_fields", Value::Object(names))?;
    heap.set_attr(class, "__match_args__", Value::Object(names))?;
    if let Some(attributes) = spec.own_attributes {
        let attributes = heap.tuple(attributes.iter().map(|name| Value::from(*name)).collect())?;
        heap.set_attr(class, "_attributes", Value::Object(attributes))?;
    }
    if let Some(fields) = spec.fields {
        let type_fields = heap.dict()?;
        let _type_fields = heap.root(Value::Object(type_fields))?;
        for &(name, kind) in fields {
            let field = annotation(heap, classes, kind)?;
            heap.dict_set(type_fields, Value::from(name), field)?;
        }
        heap.set_attr(class, "_field_types", Value::Object(type_fields))?;
    }
    for &name in spec.none_defaults {
        heap.set_attr(class, name, Value::None)?;
    }
    heap.set_attr(class, "__doc__", spec.doc.map_or(Value::None, Value::from))
}

fn annotation(
    heap: &Heap,
    classes: &HashMap<&str, ObjectHandle>,
    kind: FieldKind,
) -> RuntimeResult<Value> {
    let name = match kind {
        FieldKind::Scalar(name) | FieldKind::Optional(name) | FieldKind::List(name) => name,
    };
    let element = Value::Object(match name {
        "int" => heap.builtin_type(BuiltinType::Int)?,
        "str" => heap.builtin_type(BuiltinType::Str)?,
        "object" => heap.builtin_type(BuiltinType::Object)?,
        name => classes[name],
    });
    match kind {
        FieldKind::Scalar(_) => Ok(element),
        FieldKind::Optional(_) => heap.union_from_values(vec![element, Value::None], true),
        FieldKind::List(_) => Ok(Value::Object(heap.generic_alias(
            Value::Object(heap.builtin_type(BuiltinType::List)?),
            element,
            false,
        )?)),
    }
}

fn install_methods(heap: &Heap, ast: ObjectHandle, load: ObjectHandle) -> RuntimeResult<()> {
    let load = heap.instance(load)?;
    let _load = heap.root(Value::Object(load))?;
    for (name, parameter, code, environment) in [
        ("__new__", "cls", allocate_node as NativeCode, None),
        ("__init__", "self", initialize_node, Some(load)),
    ] {
        let function = NativeFunction {
            code,
            environment,
            metadata: FunctionMetadata {
                name: name.into(),
                qualname: format!("AST.{name}"),
                module: "ast".into(),
                signature: Signature {
                    parameters: vec![Parameter::required(parameter, ParameterKind::PositionalOnly)],
                    varargs: Some("args".into()),
                    varkw: Some("kwargs".into()),
                },
                ..Default::default()
            },
        };
        // The initializer is an ordinary descriptor whose traced environment
        // owns the shared Load context, also when _ast is reimported.
        let function = if environment.is_some() {
            heap.function(function)?
        } else {
            heap.builtin_function(function)?
        };
        heap.set_attr(ast, name, Value::Object(function))?;
    }
    let repr = heap.slot_wrapper_descriptor(ast, "__repr__", None, repr_node)?;
    heap.set_attr(ast, "__repr__", Value::Object(repr))
}

fn cached_class(heap: &Heap, name: &'static str) -> RuntimeResult<ObjectHandle> {
    heap.cached_native_class(name)?
        .ok_or(RuntimeError::Unsupported("AST class metadata is not initialized"))
}

fn allocate_node(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let class = call
        .get("cls")
        .and_then(Value::object)
        .filter(|&class| heap.kind(class) == Ok(ObjectKind::Type))
        .ok_or_else(|| RuntimeError::TypeError("AST.__new__ requires a type".into()))?;
    if !heap.is_subclass(class, cached_class(heap, "ast.AST")?)? {
        return Err(RuntimeError::TypeError("AST.__new__ requires an AST subclass".into()));
    }
    Ok(Value::Object(heap.instance(class)?))
}

fn optional_attribute(heap: &mut Heap, owner: Value, name: &str) -> RuntimeResult<Option<RootGuard>> {
    match heap.get_attribute(owner, name) {
        Ok(value) => Ok(Some(value)),
        Err(error) if heap.import_attribute_missing(&error)? => Ok(None),
        Err(error) => Err(error),
    }
}

fn names(heap: &mut Heap, class: Value, name: &str) -> RuntimeResult<Vec<std::rc::Rc<str>>> {
    let sequence = heap.get_attribute(class, name)?;
    let iterator = get_iterator(heap, sequence.get()?)?;
    let mut names = Vec::new();
    while let Some(value) = iterator_next(heap, &iterator.get()?)? {
        let name = heap.native_unicode(&value.get()?)?.ok_or_else(|| {
            RuntimeError::TypeError("AST field and attribute names must be strings".into())
        })?;
        names.push(name);
    }
    Ok(names)
}

fn deprecation(heap: &mut Heap, message: String) -> RuntimeResult<()> {
    let modules = heap.modules_dict()?;
    let Some(warnings) = heap.dict_get(modules, &Value::from("warnings"))? else {
        return Ok(());
    };
    if warnings == Value::None {
        return Ok(());
    }
    if let Some(warn) = optional_attribute(heap, warnings, "warn")? {
        let category = heap.builtin_type(BuiltinType::DeprecationWarning)?;
        let mut arguments = CallArgs::default();
        arguments.positional(Value::from(message));
        arguments.positional(Value::Object(category));
        heap.call_value(warn.get()?, arguments)?;
    }
    Ok(())
}

fn initialize_node(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let receiver = call.get("self").expect("bound AST instance").clone();
    let class = heap.type_of(&receiver)?;
    if !heap.is_subclass(class, cached_class(heap, "ast.AST")?)? {
        return Err(RuntimeError::TypeError("AST.__init__ requires an AST instance".into()));
    }
    let type_name = heap.type_metadata(class)?.name;
    let class = Value::Object(class);
    let fields = names(heap, class.clone(), "_fields")?;
    if call.varargs.len() > fields.len() {
        return Err(RuntimeError::TypeError(format!(
            "{type_name} constructor takes at most {} positional arguments",
            fields.len(),
        )));
    }

    let mut remaining: HashSet<_> = fields.iter().cloned().collect();
    for (name, value) in fields.iter().zip(call.varargs) {
        heap.set_attribute(receiver.clone(), name, value)?;
        remaining.remove(name);
    }
    let mut attributes = None;
    for (name, value) in call.varkw {
        if fields.iter().any(|field| field.as_ref() == name) {
            if !remaining.remove(name.as_str()) {
                return Err(RuntimeError::TypeError(format!(
                    "{type_name} got multiple values for argument '{name}'",
                )));
            }
        } else {
            if attributes.is_none() {
                attributes = Some(names(heap, class.clone(), "_attributes")?);
            }
            if !attributes.as_ref().unwrap().iter().any(|attribute| attribute.as_ref() == name) {
                deprecation(
                    heap,
                    format!("{type_name}.__init__ got an unexpected keyword argument '{name}'. Arbitrary attributes are deprecated in Python 3.14."),
                )?;
            }
        }
        heap.set_attribute(receiver.clone(), &name, value)?;
    }
    if remaining.is_empty() {
        return Ok(Value::None);
    }
    let Some(types) = optional_attribute(heap, class, "_field_types")? else {
        return Ok(Value::None);
    };
    let types = types
        .get()?
        .object()
        .filter(|&types| heap.kind(types) == Ok(ObjectKind::Dict))
        .ok_or_else(|| RuntimeError::TypeError("AST _field_types must be a dict".into()))?;
    let context = cached_class(heap, "ast.expr_context")?;
    let list_annotation = heap.builtin_type(BuiltinType::GenericAlias)?;
    for field in fields {
        if !remaining.remove(&field) {
            continue;
        }
        let field_name = Value::Unicode(field.clone());
        let Some(annotation) = heap.dict_get(types, &field_name)? else {
            deprecation(heap, format!("Field '{field}' is missing from {type_name}._field_types."))?;
            continue;
        };
        if annotation.object().is_some_and(|handle| heap.kind(handle) == Ok(ObjectKind::Union)) {
            // Optional fields have their None default on the class.
            continue;
        }
        let value = if heap.type_of(&annotation)? == list_annotation {
            Value::Object(heap.list(Vec::new())?)
        } else if annotation == Value::Object(context) {
            Value::Object(environment.expect("native AST Load context"))
        } else {
            deprecation(
                heap,
                format!("{type_name}.__init__ missing 1 required positional argument: '{field}'. This will become an error in Python 3.15."),
            )?;
            continue;
        };
        heap.set_attribute(receiver.clone(), &field, value)?;
    }
    Ok(Value::None)
}

thread_local! {
    static DISPLAYING: RefCell<Vec<ObjectHandle>> = const { RefCell::new(Vec::new()) };
}

struct Displaying;

impl Drop for Displaying {
    fn drop(&mut self) {
        DISPLAYING.with(|record| {
            record.borrow_mut().pop();
        });
    }
}

fn repr_node(heap: &mut Heap, environment: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let receiver = heap.native_method_receiver(environment)?;
    render_node(heap, receiver, 3).map(Value::from)
}

fn render_node(heap: &mut Heap, value: Value, depth: u8) -> RuntimeResult<String> {
    let class = heap.type_of(&value)?;
    let name = heap.type_metadata(class)?.name;
    let handle = value.object().expect("native AST instance");
    if depth == 0
        || !DISPLAYING.with(|record| {
            let mut displaying = record.borrow_mut();
            if displaying.contains(&handle) || displaying.len() >= 128 {
                return false;
            }
            displaying.push(handle);
            true
        })
    {
        return Ok(format!("{name}(...)"));
    }
    let _displaying = Displaying;
    let fields = names(heap, Value::Object(class), "_fields")?;
    let mut entries = Vec::with_capacity(fields.len());
    for field in fields {
        let member = heap.get_attribute(value.clone(), &field)?;
        entries.push(format!(
            "{field}={}",
            render_field(heap, member.get()?, depth)?,
        ));
    }
    Ok(format!("{name}({})", entries.join(", ")))
}

fn render_field(heap: &mut Heap, value: Value, depth: u8) -> RuntimeResult<String> {
    if let Some(handle) = value.object() {
        let values = match heap.kind(handle)? {
            ObjectKind::List => Some((heap.list_items(handle)?, '[', ']')),
            ObjectKind::Tuple => Some((heap.tuple_items(handle)?, '(', ')')),
            _ => None,
        };
        if let Some((values, open, close)) = values {
            match values.as_slice() {
                [] => return representation_value(heap, &value),
                [only] => {
                    return Ok(format!("{open}{}{close}", render_member(heap, only.clone(), depth)?));
                }
                [first, middle @ .., last] => {
                    let first = render_member(heap, first.clone(), depth)?;
                    let last = render_member(heap, last.clone(), depth)?;
                    let omission = if middle.is_empty() { "" } else { ", ..." };
                    return Ok(format!("{open}{first}{omission}, {last}{close}"));
                }
            }
        }
    }
    render_member(heap, value, depth)
}

fn render_member(heap: &mut Heap, value: Value, depth: u8) -> RuntimeResult<String> {
    if heap.is_subclass(heap.type_of(&value)?, cached_class(heap, "ast.AST")?)? {
        render_node(heap, value, depth - 1)
    } else {
        representation_value(heap, &value)
    }
}
