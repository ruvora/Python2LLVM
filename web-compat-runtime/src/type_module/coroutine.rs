//! Generator-based coroutine adaptation over existing AOT continuations.
use crate::*;
const WRAPPER: &str = "types._GeneratorWrapper";
const WRAPPED: &str = "_GeneratorWrapper__wrapped";
const IS_GENERATOR: &str = "_GeneratorWrapper__isgen";

fn optional(heap: &mut Heap, receiver: Value, name: &str) -> RuntimeResult<Option<Value>> {
    match heap.get_attribute(receiver, name) {
        Ok(value) => Ok(Some(value.get()?)),
        Err(error) if heap.error_matches(&error, BuiltinType::AttributeError)? => {
            if let RuntimeError::Raised(error) = error {
                heap.clear_exception(error)?;
            }
            Ok(None)
        }
        Err(error) => Err(error),
    }
}
fn normal_function(
    heap: &Heap,
    module: ObjectHandle,
    name: &str,
    code: NativeCode,
    parameters: Vec<Parameter>,
    varargs: Option<&str>,
    environment: Option<ObjectHandle>,
) -> RuntimeResult<ObjectHandle> {
    heap.function_with_globals(
        NativeFunction {
            code,
            environment,
            metadata: FunctionMetadata {
                name: name.into(),
                qualname: format!("_GeneratorWrapper.{name}"),
                module: "types".into(),
                signature: Signature {
                    parameters,
                    varargs: varargs.map(str::to_owned),
                    ..Default::default()
                },
                ..Default::default()
            },
        },
        module,
        None,
    )
}
fn required(name: &str) -> Parameter {
    Parameter::required(name, ParameterKind::PositionalOrKeyword)
}

pub(super) fn initialize_wrapper(heap: &mut Heap, module: ObjectHandle) -> RuntimeResult<()> {
    let class = if let Some(class) = heap.cached_native_class(WRAPPER)? {
        class
    } else {
        let class = heap.type_object(TypeMetadata {
            name: "_GeneratorWrapper".into(),
            module: "types".into(),
            bases: vec![heap.builtin_type(BuiltinType::Object)?],
        })?;
        let _class = heap.root(Value::Object(class))?;
        heap.set_attr(class, "__module__", Value::from("types"))?;
        heap.set_attr(class, "__doc__", Value::None)?;
        let namespace = heap.dict()?;
        let _namespace = heap.root(Value::Object(namespace))?;
        heap.configure_type_slots(class, namespace)?;
        heap.install_type_slot_descriptors(class, namespace)?;
        let init = normal_function(
            heap,
            module,
            "__init__",
            initialize,
            vec![required("self"), required("gen")],
            None,
            None,
        )?;
        heap.set_attr(class, "__init__", Value::Object(init))?;
        for (name, code, parameters, rest) in [
            (
                "send",
                send as NativeCode,
                vec![required("self"), required("val")],
                None,
            ),
            (
                "throw",
                throw,
                vec![required("self"), required("tp")],
                Some("rest"),
            ),
            ("close", close, vec![required("self")], None),
            ("__next__", next, vec![required("self")], None),
        ] {
            let function = normal_function(heap, module, name, code, parameters, rest, None)?;
            heap.set_attr(class, name, Value::Object(function))?;
        }
        let iter = normal_function(
            heap,
            module,
            "__iter__",
            iter,
            vec![required("self")],
            None,
            None,
        )?;
        heap.set_attr(class, "__iter__", Value::Object(iter))?;
        heap.set_attr(class, "__await__", Value::Object(iter))?;
        for (name, alias) in [
            ("gi_code", "cr_code"),
            ("gi_frame", "cr_frame"),
            ("gi_running", "cr_running"),
            ("gi_yieldfrom", "cr_await"),
            ("gi_suspended", "cr_suspended"),
        ] {
            let environment = heap.tuple(vec![Value::from(name)])?;
            let getter = normal_function(
                heap,
                module,
                name,
                property_get,
                vec![required("self")],
                None,
                Some(environment),
            )?;
            let property =
                heap.property(Value::Object(getter), Value::None, Value::None, Value::None)?;
            heap.set_attr(class, name, Value::Object(property))?;
            heap.set_attr(class, alias, Value::Object(property))?;
            heap.property_set_name(property, Value::Object(class), Value::from(alias))?;
        }
        heap.cache_native_class(WRAPPER, class)?;
        class
    };
    heap.set_attr(module, "_GeneratorWrapper", Value::Object(class))
}

pub(super) fn decorate(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let function = call.get("func").expect("bound coroutine callable").clone();
    let _function = heap.root(function.clone())?;
    if !heap.annotation_callable(&function)? {
        return Err(RuntimeError::TypeError(
            "types.coroutine() expects a callable".into(),
        ));
    }
    if let Some(handle) = function
        .object()
        .filter(|handle| heap.kind(*handle) == Ok(ObjectKind::Function))
    {
        if heap.mark_iterable_coroutine_function(handle)? {
            return Ok(function);
        }
    }
    let module = environment.ok_or(RuntimeError::Unsupported(
        "types.coroutine globals are missing",
    ))?;
    let captures = heap.tuple(vec![function.clone(), Value::Object(module)])?;
    let wrapper = heap.function_with_globals(
        NativeFunction {
            code: wrapped_call,
            environment: Some(captures),
            metadata: FunctionMetadata {
                name: "wrapped".into(),
                qualname: "coroutine.<locals>.wrapped".into(),
                module: "types".into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    varkw: Some("kwargs".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        },
        module,
        None,
    )?;
    let _wrapper = heap.root(Value::Object(wrapper))?;
    let mut code = NativeCodeMetadata::new(
        "<native types.coroutine>",
        "wrapped",
        "coroutine.<locals>.wrapped",
        1,
    );
    code.native_key = "native/types.coroutine/wrapped".into();
    code.flags = 15;
    code.varnames = vec!["args".into(), "kwargs".into()];
    let code = heap.native_code(code)?;
    heap.attach_function_code(wrapper, code)?;
    // The default functools.update_wrapper assignments/update, operating on
    // the real objects. __wrapped__ is installed last, after dictionary update.
    for name in [
        "__module__",
        "__name__",
        "__qualname__",
        "__doc__",
        "__annotate__",
        "__type_params__",
    ] {
        if let Some(value) = optional(heap, function.clone(), name)? {
            heap.set_attribute(Value::Object(wrapper), name, value)?;
        }
    }
    if let Some(dictionary) = optional(heap, function.clone(), "__dict__")? {
        let destination = heap.function_dictionary(wrapper)?;
        heap.dictionary_update_into(destination, dictionary)?;
    }
    heap.set_attribute(Value::Object(wrapper), "__wrapped__", function)?;
    Ok(Value::Object(wrapper))
}

fn wrapped_call(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let values = heap.tuple_items(env.ok_or(RuntimeError::Unsupported(
        "coroutine wrapper captures are missing",
    ))?)?;
    let function = values[0].clone();
    let arguments = CallArgs {
        arguments: call
            .varargs
            .into_iter()
            .map(Argument::Positional)
            .chain(
                call.varkw
                    .into_iter()
                    .map(|(name, value)| Argument::Keyword(name, value)),
            )
            .collect(),
    };
    let result = heap.call_value(function, arguments)?;
    let value = result.get()?;
    let Some(handle) = value.object() else {
        return Ok(value);
    };
    match heap.kind(handle)? {
        ObjectKind::Coroutine => return Ok(value),
        ObjectKind::Generator if heap.generator_is_iterable_coroutine(handle)? => return Ok(value),
        ObjectKind::Generator => {
            let class = heap
                .cached_native_class(WRAPPER)?
                .ok_or(RuntimeError::Unsupported(
                    "types._GeneratorWrapper class is missing",
                ))?;
            return heap
                .call(
                    class,
                    CallArgs {
                        arguments: vec![Argument::Positional(value)],
                    },
                )?
                .get();
        }
        _ => {}
    }
    // Exact native generators are fully adapted. Custom ABC-only generators
    // need the source ABC registration/subclass-hook contract, not duck typing.
    if let Some(class) = heap.special_class(&value)? {
        if heap.lookup_type_attr(class, "__next__")?.is_some()
            && heap.lookup_type_attr(class, "send")?.is_some()
            && heap.lookup_type_attr(class, "throw")?.is_some()
            && heap.lookup_type_attr(class, "close")?.is_some()
        {
            return Err(RuntimeError::Unsupported(
                "types.coroutine custom ABC generator adaptation is not implemented",
            ));
        }
    }
    Ok(value)
}

fn initialize(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let this = call.get("self").unwrap().clone();
    let generator = call.get("gen").unwrap().clone();
    heap.set_attribute(this.clone(), WRAPPED, generator.clone())?;
    let is_generator = generator
        .object()
        .is_some_and(|handle| heap.kind(handle) == Ok(ObjectKind::Generator));
    heap.set_attribute(this.clone(), IS_GENERATOR, Value::Bool(is_generator))?;
    for name in ["__name__", "__qualname__"] {
        let value = optional(heap, generator.clone(), name)?.unwrap_or(Value::None);
        heap.set_attribute(this.clone(), name, value)?;
    }
    Ok(Value::None)
}
fn underlying(heap: &mut Heap, call: &BoundCall) -> RuntimeResult<RootGuard> {
    heap.get_attribute(call.get("self").unwrap().clone(), WRAPPED)
}
fn delegate(
    heap: &mut Heap,
    call: &BoundCall,
    name: &str,
    arguments: Vec<Value>,
) -> RuntimeResult<Value> {
    let generator = underlying(heap, call)?;
    let method = heap.get_attribute(generator.get()?, name)?;
    heap.call_value(
        method.get()?,
        CallArgs {
            arguments: arguments.into_iter().map(Argument::Positional).collect(),
        },
    )?
    .get()
}
fn send(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    delegate(heap, &call, "send", vec![call.get("val").unwrap().clone()])
}
fn throw(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let arguments = std::iter::once(call.get("tp").unwrap().clone())
        .chain(call.varargs.iter().cloned())
        .collect();
    delegate(heap, &call, "throw", arguments)
}
fn close(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    delegate(heap, &call, "close", vec![])
}
fn next(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let generator = underlying(heap, &call)?;
    next_value(heap, &generator.get()?)?.get()
}
fn iter(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let this = call.get("self").unwrap().clone();
    let is_generator = heap.get_attribute(this.clone(), IS_GENERATOR)?;
    if truthy(heap, &is_generator.get()?)? {
        underlying(heap, &call)?.get()
    } else {
        Ok(this)
    }
}
fn property_get(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let name = heap.tuple_items(env.unwrap())?[0].clone();
    let Value::Unicode(name) = name else {
        unreachable!()
    };
    let generator = underlying(heap, &call)?;
    heap.get_attribute(generator.get()?, &name)?.get()
}
