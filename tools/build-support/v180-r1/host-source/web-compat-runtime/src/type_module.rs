//! Finite native types module. Unimplemented public names fail explicitly.
use crate::*;
mod coroutine;
pub(crate) mod simple_namespace;
const PUBLIC_NAMES: &[&str] = &[
    "AsyncGeneratorType",
    "BuiltinFunctionType",
    "BuiltinMethodType",
    "CellType",
    "ClassMethodDescriptorType",
    "CodeType",
    "CoroutineType",
    "EllipsisType",
    "FrameType",
    "FunctionType",
    "GeneratorType",
    "GenericAlias",
    "GetSetDescriptorType",
    "LambdaType",
    "MappingProxyType",
    "MemberDescriptorType",
    "MethodDescriptorType",
    "MethodType",
    "MethodWrapperType",
    "ModuleType",
    "NoneType",
    "NotImplementedType",
    "SimpleNamespace",
    "TracebackType",
    "UnionType",
    "WrapperDescriptorType",
    "new_class",
    "resolve_bases",
    "prepare_class",
    "get_original_bases",
    "DynamicClassAttribute",
    "coroutine",
];
pub fn initialize_types(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let module = environment.ok_or_else(|| {
        RuntimeError::RuntimeError("types initializer requires its actual module".into())
    })?;
    heap.set_attr(module, "__builtins__", Value::Object(heap.builtins()?))?;
    heap.set_attr(
        module,
        "__doc__",
        Value::from(
            "\nDefine names for built-in types that aren't directly accessible as a builtin.\n",
        ),
    )?;
    for (name, kind) in [
        ("AsyncGeneratorType", BuiltinType::AsyncGenerator),
        ("BuiltinFunctionType", BuiltinType::BuiltinFunctionOrMethod),
        ("BuiltinMethodType", BuiltinType::BuiltinFunctionOrMethod),
        ("CellType", BuiltinType::Cell),
        (
            "ClassMethodDescriptorType",
            BuiltinType::ClassMethodDescriptor,
        ),
        ("CodeType", BuiltinType::Code),
        ("CoroutineType", BuiltinType::Coroutine),
        ("EllipsisType", BuiltinType::EllipsisType),
        ("FrameType", BuiltinType::Frame),
        ("FunctionType", BuiltinType::Function),
        ("GeneratorType", BuiltinType::Generator),
        ("GenericAlias", BuiltinType::GenericAlias),
        ("GetSetDescriptorType",BuiltinType::GetSetDescriptor),
        ("LambdaType", BuiltinType::Function),
        ("MappingProxyType", BuiltinType::MappingProxy),
        ("MethodDescriptorType", BuiltinType::MethodDescriptor),
        ("MemberDescriptorType",BuiltinType::MemberDescriptor),
        ("MethodType", BuiltinType::Method),
        ("MethodWrapperType", BuiltinType::MethodWrapper),
        ("ModuleType", BuiltinType::Module),
        ("NoneType", BuiltinType::NoneType),
        ("NotImplementedType", BuiltinType::NotImplementedType),
        ("TracebackType", BuiltinType::Traceback),
        ("UnionType", BuiltinType::Union),
        ("WrapperDescriptorType", BuiltinType::WrapperDescriptor),
    ] {
        heap.set_attr(module, name, Value::Object(heap.builtin_type(kind)?))?;
    }
    let namespace = simple_namespace::class(heap)?;
    heap.set_attr(module, "SimpleNamespace", Value::Object(namespace))?;
    for (name, code) in [
        ("resolve_bases", resolve_bases as NativeCode),
        ("get_original_bases", get_original_bases),
        ("coroutine", coroutine::decorate),
        ("__getattr__", pending_attribute),
    ] {
        let argument = match name {
            "resolve_bases" => "bases",
            "get_original_bases" => "cls",
            "coroutine" => "func",
            _ => "name",
        };
        let function = heap.function_with_globals(
            NativeFunction {
                code,
                environment: Some(module),
                metadata: FunctionMetadata {
                    name: name.into(),
                    qualname: name.into(),
                    module: "types".into(),
                    signature: Signature {
                        parameters: vec![Parameter::required(
                            argument,
                            ParameterKind::PositionalOrKeyword,
                        )],
                        ..Default::default()
                    },
                    ..Default::default()
                },
            },
            module,
            None,
        )?;
        heap.set_attr(module, name, Value::Object(function))?;
    }
    coroutine::initialize_wrapper(heap, module)?;
    heap.set_attr(
        module,
        "__all__",
        Value::Object(heap.list(PUBLIC_NAMES.iter().copied().map(Value::from).collect())?),
    )?;
    Ok(Value::None)
}
impl Heap {
    pub fn resolve_type_bases(&self, bases: Value) -> RuntimeResult<Value> {
        let _bases = self.root(bases.clone())?;
        let handle = bases.object().ok_or(RuntimeError::Unsupported(
            "native types.resolve_bases currently requires list or tuple",
        ))?;
        let values = match self.kind(handle)? {
            ObjectKind::List => self.list_items(handle)?,
            ObjectKind::Tuple => self.tuple_items(handle)?,
            _ => {
                return Err(RuntimeError::Unsupported(
                    "native types.resolve_bases currently requires list or tuple",
                ));
            }
        };
        let mut output = values
            .iter()
            .cloned()
            .map(|v| self.root(v))
            .collect::<RuntimeResult<Vec<_>>>()?;
        let mut index = 0usize;
        let mut shift = 0isize;
        let mut changed = false;
        loop {
            let base = if self.kind(handle)? == ObjectKind::List {
                self.list_items(handle)?.get(index).cloned()
            } else {
                values.get(index).cloned()
            };
            let Some(base) = base else { break };
            let source_index = index;
            index = index.checked_add(1).ok_or(RuntimeError::Unsupported(
                "native base resolution index limit reached",
            ))?;
            let _base = self.root(base.clone())?;
            if base.object().is_none() {
                continue;
            }
            if base
                .object()
                .is_some_and(|h| self.kind(h) == Ok(ObjectKind::Type))
            {
                continue;
            }
            let Some(_) = self.optional_type_attribute(base.clone(), "__mro_entries__")? else {
                continue;
            };
            let mut facade = self.clone();
            let method = facade.get_attribute(base, "__mro_entries__")?.get()?;
            let callable = method
                .object()
                .ok_or_else(|| RuntimeError::TypeError("__mro_entries__ is not callable".into()))?;
            let replacement = facade.call(
                callable,
                CallArgs {
                    arguments: vec![Argument::Positional(bases.clone())],
                },
            )?;
            let replacement = replacement.get()?;
            let Some(tuple) = replacement
                .object()
                .filter(|h| self.kind(*h) == Ok(ObjectKind::Tuple))
            else {
                return Err(RuntimeError::TypeError(
                    "__mro_entries__ must return a tuple".into(),
                ));
            };
            let replacements = self
                .tuple_items(tuple)?
                .into_iter()
                .map(|v| self.root(v))
                .collect::<RuntimeResult<Vec<_>>>()?;
            let start = (source_index as isize)
                .checked_add(shift)
                .ok_or(RuntimeError::Unsupported(
                    "native base resolution shift limit reached",
                ))?
                .max(0) as usize;
            let start = start.min(output.len());
            let end = start.saturating_add(1).min(output.len());
            let count = replacements.len();
            output.splice(start..end, replacements);
            shift = shift
                .checked_add(count as isize - 1)
                .ok_or(RuntimeError::Unsupported(
                    "native base resolution shift limit reached",
                ))?;
            changed = true;
        }
        if changed {
            Ok(Value::Object(
                self.tuple(
                    output
                        .into_iter()
                        .map(|v| v.get())
                        .collect::<RuntimeResult<Vec<_>>>()?,
                )?,
            ))
        } else {
            Ok(bases)
        }
    }
}
fn resolve_bases(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    heap.resolve_type_bases(call.get("bases").expect("bases").clone())
}
fn get_original_bases(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let value = call.get("cls").expect("cls").clone();
    let Some(class) = value
        .object()
        .filter(|h| heap.kind(*h) == Ok(ObjectKind::Type))
    else {
        return Err(RuntimeError::TypeError(format!(
            "Expected an instance of type, not '{}'",
            heap.type_metadata(heap.type_of(&value)?)?.name
        )));
    };
    let dictionary = heap.get_attribute(Value::Object(class), "__dict__")?;
    let method = heap.get_attribute(dictionary.get()?, "get")?;
    let defaults = heap.get_attribute(Value::Object(class), "__bases__")?;
    let callable = method
        .get()?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("class namespace get is not callable".into()))?;
    heap.call(
        callable,
        CallArgs {
            arguments: vec![
                Argument::Positional(Value::from("__orig_bases__")),
                Argument::Positional(defaults.get()?),
            ],
        },
    )?
    .get()
}
fn pending_attribute(
    _heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let Value::Unicode(name) = call.get("name").expect("name") else {
        return Err(RuntimeError::TypeError(
            "types attribute name must be str".into(),
        ));
    };
    let message = match name.as_ref() {
        "MemberDescriptorType" => Some("actual native slot member descriptors are not implemented"),
        "new_class" | "prepare_class" => {
            Some("these dynamic types class-creation source ports are not implemented")
        }
        "DynamicClassAttribute" => {
            Some("types.DynamicClassAttribute native descriptor semantics are not implemented")
        }
        _ => None,
    };
    if let Some(message) = message {
        return Err(RuntimeError::Unsupported(message));
    }
    let module = environment.ok_or(RuntimeError::Unsupported(
        "types attribute handler has no module",
    ))?;
    Err(RuntimeError::AttributeMissing {
        object: module,
        name: name.to_string(),
    })
}
