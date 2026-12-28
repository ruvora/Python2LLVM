//! Pydantic's fixed-offset timezone deriving from the actual AOT datetime
//! class. datetime owns normalization and timedelta arithmetic.
use super::*;
use num_traits::ToPrimitive;

pub(super) fn initialize(heap: &Heap, module: ObjectHandle) -> RuntimeResult<()> {
    // Runtime embedders can use the validation/JSON bridge without datetime.
    // The original package's unconditional TzInfo import resolves this real
    // type as soon as the surrounding Python package needs it.
    let getter = native_function(heap, module, "__getattr__", module_attribute)?;
    heap.set_attr(module, "__getattr__", Value::Object(getter))
}

fn module_attribute(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let args = parse_arguments(
        &call,
        "pydantic_core._pydantic_core.__getattr__",
        &["name"],
        1,
        1,
    )?;
    let module = environment
        .ok_or_else(|| RuntimeError::TypeError("missing pydantic-core module".into()))?;
    let name = heap
        .native_unicode(args[0].as_ref().expect("required name"))?
        .ok_or_else(|| RuntimeError::TypeError("module attribute name must be a string".into()))?;
    if name.as_ref() != "TzInfo" {
        return Err(RuntimeError::AttributeMissing {
            object: module,
            name: name.to_string(),
        });
    }
    if let Some(existing) = heap.get_attr(module, "TzInfo")? {
        return Ok(existing);
    }
    let datetime = heap.import_from("datetime", "tzinfo")?;
    let base = datetime
        .get()?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("datetime.tzinfo is not a class".into()))?;
    let class = heap.type_object(TypeMetadata {
        name: "TzInfo".into(),
        module: MODULE.into(),
        bases: vec![base],
    })?;
    let _class = heap.root(Value::Object(class))?;
    heap.set_metaclass(class, Some(heap.builtin_type(BuiltinType::Type)?))?;
    heap.set_attr(class, "__module__", Value::from(MODULE))?;
    let namespace = heap.dict()?;
    let _namespace = heap.root(Value::Object(namespace))?;
    let slots = heap.tuple(Vec::new())?;
    heap.dict_set(namespace, Value::from("__slots__"), Value::Object(slots))?;
    heap.configure_type_slots(class, namespace)?;
    let new = native_function(heap, module, "__new__", timezone_new)?;
    let new = heap.static_method(new)?;
    heap.set_attr(class, "__new__", Value::Object(new))?;
    install_methods(
        heap,
        class,
        &[
            ("utcoffset", utcoffset),
            ("tzname", tzname),
            ("dst", dst),
            ("fromutc", fromutc),
            ("__repr__", timezone_repr),
            ("__str__", timezone_str),
            ("__eq__", timezone_eq),
        ],
    )?;
    heap.set_attr(module, "TzInfo", Value::Object(class))?;
    Ok(Value::Object(class))
}

fn timezone_new(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let (class, call) = constructor_arguments(call)?;
    let args = parse_arguments(&call, "TzInfo", &["seconds"], 1, 0)?;
    let number = match &args[0] {
        None => 0.0,
        Some(Value::Float(number)) => *number,
        Some(value) => heap
            .native_integer(value)?
            .ok_or_else(|| RuntimeError::TypeError("TzInfo seconds must be a real number".into()))?
            .to_f64()
            .ok_or_else(|| {
                RuntimeError::OverflowError("seconds integer too large to convert to float".into())
            })?,
    };
    let offset = number as i32;
    if !(-86400..86400).contains(&offset) {
        return Err(RuntimeError::ValueError(format!(
            "TzInfo offset must be strictly between -86400 and 86400 (24 hours) seconds, got {offset}"
        )));
    }
    allocate(heap, class, PydanticObject::TzInfo(offset))
}

fn seconds(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<i32> {
    match &*payload(heap, env)? {
        PydanticObject::TzInfo(offset) => Ok(*offset),
        _ => Err(RuntimeError::TypeError("expected native TzInfo".into())),
    }
}

fn timedelta(heap: &mut Heap, offset: i32) -> RuntimeResult<RootGuard> {
    let ty = heap.import_from("datetime", "timedelta")?;
    let mut args = CallArgs::default();
    args.keyword("seconds", Value::from(i64::from(offset)));
    heap.call_value(ty.get()?, args)
}

fn utcoffset(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    parse_arguments(&call, "TzInfo.utcoffset", &["_dt"], 1, 1)?;
    let offset = seconds(heap, env)?;
    timedelta(heap, offset)?.get()
}

fn tzname(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    parse_arguments(&call, "TzInfo.tzname", &["_dt"], 1, 1)?;
    timezone_str(heap, env, BoundCall::default())
}

fn dst(_: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    parse_arguments(&call, "TzInfo.dst", &["_dt"], 1, 1)?;
    Ok(Value::None)
}

fn fromutc(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let args = parse_arguments(&call, "TzInfo.fromutc", &["dt"], 1, 1)?;
    let date = args[0].clone().expect("required datetime");
    let datetime = heap.import_from("datetime", "datetime")?;
    let datetime = datetime.get()?.object().expect("datetime class");
    if !heap.is_subclass(heap.type_of(&date)?, datetime)? {
        return Err(RuntimeError::TypeError(
            "fromutc: argument must be a datetime".into(),
        ));
    }
    if heap.get_attribute(date.clone(), "tzinfo")?.get()? != heap.native_method_receiver(env)? {
        return Err(RuntimeError::ValueError(
            "fromutc: dt.tzinfo is not self".into(),
        ));
    }
    let offset = seconds(heap, env)?;
    let delta = timedelta(heap, offset)?;
    binary_operation(heap, date, delta.get()?, BinaryOperator::Add)
}

fn timezone_repr(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::from(format!("TzInfo({})", seconds(heap, env)?)))
}

fn timezone_str(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let offset = seconds(heap, env)?;
    if offset == 0 {
        return Ok(Value::from("UTC"));
    }
    let sign = if offset < 0 { '-' } else { '+' };
    let offset = offset.unsigned_abs();
    let mut text = format!("{sign}{:02}:{:02}", offset / 3600, (offset % 3600) / 60);
    if offset % 60 != 0 {
        text.push_str(&format!(":{:02}", offset % 60));
    }
    Ok(Value::from(text))
}

fn timezone_eq(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let args = parse_arguments(&call, "TzInfo.__eq__", &["other"], 1, 1)?;
    let Some(object) = args[0].as_ref().and_then(Value::object) else {
        return Ok(Value::NotImplemented);
    };
    if heap.kind(object)? != ObjectKind::Instance {
        return Ok(Value::NotImplemented);
    }
    if let Some(NativeInstancePayload::Pydantic(data)) = heap.native_instance_payload(object)? {
        if let PydanticObject::TzInfo(offset) = &*data {
            return Ok(Value::Bool(*offset == seconds(heap, env)?));
        }
    }
    Ok(Value::NotImplemented)
}
