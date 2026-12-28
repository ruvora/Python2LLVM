//! Native `__future__` feature records. Compiler flags are handled by the AOT
//! parser; this ordinary module still participates in real import dispatch.
use crate::{
    BoundCall, BuiltinType, FunctionMetadata, Heap, NativeCode, NativeFunction, ObjectHandle,
    Parameter, ParameterKind, RuntimeError, RuntimeResult, Signature, TypeMetadata, Value,
};

fn method(
    heap: &Heap,
    class: ObjectHandle,
    module: ObjectHandle,
    name: &str,
    code: NativeCode,
    parameters: Vec<Parameter>,
) -> RuntimeResult<()> {
    let value = heap.function_with_globals(
        NativeFunction {
            code,
            environment: Some(module),
            metadata: FunctionMetadata {
                name: name.into(),
                qualname: format!("_Feature.{name}"),
                module: "__future__".into(),
                signature: Signature {
                    parameters,
                    ..Default::default()
                },
                ..Default::default()
            },
        },
        module,
        None,
    )?;
    heap.set_attr(class, name, Value::Object(value))
}
fn initialize_feature(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    args: BoundCall,
) -> RuntimeResult<Value> {
    let receiver = args
        .get("self")
        .and_then(Value::object)
        .ok_or_else(|| RuntimeError::TypeError("_Feature.__init__ requires an instance".into()))?;
    for (argument, attribute) in [
        ("optionalRelease", "optional"),
        ("mandatoryRelease", "mandatory"),
        ("compiler_flag", "compiler_flag"),
    ] {
        heap.set_attr(receiver, attribute, args.get(argument).unwrap().clone())?;
    }
    Ok(Value::None)
}
fn optional(heap: &mut Heap, _: Option<ObjectHandle>, args: BoundCall) -> RuntimeResult<Value> {
    feature_field(heap, &args, "optional")
}
fn mandatory(heap: &mut Heap, _: Option<ObjectHandle>, args: BoundCall) -> RuntimeResult<Value> {
    feature_field(heap, &args, "mandatory")
}
fn feature_field(heap: &mut Heap, args: &BoundCall, name: &str) -> RuntimeResult<Value> {
    heap.get_attribute(args.get("self").unwrap().clone(), name)?
        .get()
}
fn feature_repr(heap: &mut Heap, _: Option<ObjectHandle>, args: BoundCall) -> RuntimeResult<Value> {
    let values = ["optional", "mandatory", "compiler_flag"]
        .into_iter()
        .map(|name| feature_field(heap, &args, name))
        .collect::<RuntimeResult<Vec<_>>>()?;
    let tuple = heap.tuple(values)?;
    Ok(Value::from(format!(
        "_Feature{}",
        crate::representation_value(heap, &Value::Object(tuple))?
    )))
}
fn release(heap: &Heap, parts: (i64, i64, i64, &str, i64)) -> RuntimeResult<Value> {
    Ok(Value::Object(heap.tuple(vec![
        Value::from(parts.0),
        Value::from(parts.1),
        Value::from(parts.2),
        Value::from(parts.3),
        Value::from(parts.4),
    ])?))
}
pub fn initialize_future(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let module = environment.ok_or_else(|| {
        RuntimeError::TypeError("__future__ initializer requires a module".into())
    })?;
    let class = heap.type_object(TypeMetadata {
        name: "_Feature".into(),
        module: "__future__".into(),
        bases: vec![heap.builtin_type(BuiltinType::Object)?],
    })?;
    let _class_root = heap.root(Value::Object(class))?;
    let parameter = |name| Parameter::required(name, ParameterKind::PositionalOrKeyword);
    method(
        heap,
        class,
        module,
        "__init__",
        initialize_feature,
        vec![
            parameter("self"),
            parameter("optionalRelease"),
            parameter("mandatoryRelease"),
            parameter("compiler_flag"),
        ],
    )?;
    for (name, code) in [
        ("getOptionalRelease", optional as NativeCode),
        ("getMandatoryRelease", mandatory),
        ("__repr__", feature_repr),
    ] {
        method(heap, class, module, name, code, vec![parameter("self")])?;
    }
    heap.set_attr(module, "_Feature", Value::Object(class))?;
    let features = [
        (
            "nested_scopes",
            (2, 1, 0, "beta", 1),
            Some((2, 2, 0, "alpha", 0)),
            0x10,
            "CO_NESTED",
        ),
        (
            "generators",
            (2, 2, 0, "alpha", 1),
            Some((2, 3, 0, "final", 0)),
            0,
            "CO_GENERATOR_ALLOWED",
        ),
        (
            "division",
            (2, 2, 0, "alpha", 2),
            Some((3, 0, 0, "alpha", 0)),
            0x20000,
            "CO_FUTURE_DIVISION",
        ),
        (
            "absolute_import",
            (2, 5, 0, "alpha", 1),
            Some((3, 0, 0, "alpha", 0)),
            0x40000,
            "CO_FUTURE_ABSOLUTE_IMPORT",
        ),
        (
            "with_statement",
            (2, 5, 0, "alpha", 1),
            Some((2, 6, 0, "alpha", 0)),
            0x80000,
            "CO_FUTURE_WITH_STATEMENT",
        ),
        (
            "print_function",
            (2, 6, 0, "alpha", 2),
            Some((3, 0, 0, "alpha", 0)),
            0x100000,
            "CO_FUTURE_PRINT_FUNCTION",
        ),
        (
            "unicode_literals",
            (2, 6, 0, "alpha", 2),
            Some((3, 0, 0, "alpha", 0)),
            0x200000,
            "CO_FUTURE_UNICODE_LITERALS",
        ),
        (
            "barry_as_FLUFL",
            (3, 1, 0, "alpha", 2),
            Some((4, 0, 0, "alpha", 0)),
            0x400000,
            "CO_FUTURE_BARRY_AS_BDFL",
        ),
        (
            "generator_stop",
            (3, 5, 0, "beta", 1),
            Some((3, 7, 0, "alpha", 0)),
            0x800000,
            "CO_FUTURE_GENERATOR_STOP",
        ),
        (
            "annotations",
            (3, 7, 0, "beta", 1),
            None,
            0x1000000,
            "CO_FUTURE_ANNOTATIONS",
        ),
    ];
    let mut names = Vec::new();
    for (name, optional, mandatory, flag, constant) in features {
        let feature = heap.instance(class)?;
        let _root = heap.root(Value::Object(feature))?;
        heap.set_attr(feature, "optional", release(heap, optional)?)?;
        heap.set_attr(
            feature,
            "mandatory",
            mandatory
                .map(|parts| release(heap, parts))
                .transpose()?
                .unwrap_or(Value::None),
        )?;
        heap.set_attr(feature, "compiler_flag", Value::from(flag))?;
        heap.set_attr(module, name, Value::Object(feature))?;
        heap.set_attr(module, constant, Value::from(flag))?;
        names.push(Value::from(name));
    }
    heap.set_attr(
        module,
        "all_feature_names",
        Value::Object(heap.list(names.clone())?),
    )?;
    names.insert(0, Value::from("all_feature_names"));
    heap.set_attr(module, "__all__", Value::Object(heap.list(names)?))?;
    Ok(Value::None)
}
