//! Immutable struct sequence describing the f64 payload used by native float.
use crate::native_sys_hash_info::{tuple_info_items, tuple_info_repr, tuple_info_type};
use crate::*;

pub(crate) const CLASS: &str = "sys.float_info";

const FIELDS: &[(&str, &str)] = &[
    ("max", "DBL_MAX -- maximum representable finite float"),
    ("max_exp", "DBL_MAX_EXP -- maximum int e such that radix**(e-1) is representable"),
    ("max_10_exp", "DBL_MAX_10_EXP -- maximum int e such that 10**e is representable"),
    ("min", "DBL_MIN -- Minimum positive normalized float"),
    ("min_exp", "DBL_MIN_EXP -- minimum int e such that radix**(e-1) is a normalized float"),
    ("min_10_exp", "DBL_MIN_10_EXP -- minimum int e such that 10**e is a normalized float"),
    ("dig", "DBL_DIG -- maximum number of decimal digits that can be faithfully represented in a float"),
    ("mant_dig", "DBL_MANT_DIG -- mantissa digits"),
    ("epsilon", "DBL_EPSILON -- Difference between 1 and the next representable float"),
    ("radix", "FLT_RADIX -- radix of exponent"),
    ("rounds", "FLT_ROUNDS -- rounding mode used for arithmetic operations"),
];

const TYPE_DOC: &str = "sys.float_info\n\nA named tuple holding information about the float type. It contains low level\ninformation about the precision and internal representation. Please study\nyour system's :file:`float.h` for more information.";

pub(crate) fn install(heap: &Heap, module: ObjectHandle) -> RuntimeResult<()> {
    let class = match heap.cached_native_class(CLASS)? {
        Some(class) => class,
        None => initialize_class(heap)?,
    };
    let value = heap.tuple_subtype(class, vec![
        Value::Float(f64::MAX),
        Value::from(i64::from(f64::MAX_EXP)),
        Value::from(i64::from(f64::MAX_10_EXP)),
        Value::Float(f64::MIN_POSITIVE),
        Value::from(i64::from(f64::MIN_EXP)),
        Value::from(i64::from(f64::MIN_10_EXP)),
        Value::from(i64::from(f64::DIGITS)),
        Value::from(i64::from(f64::MANTISSA_DIGITS)),
        Value::Float(f64::EPSILON),
        Value::from(i64::from(f64::RADIX)),
        Value::from(1), // IEEE 754's round-to-nearest, ties-to-even default.
    ])?;
    let _value = heap.root(Value::Object(value))?;
    heap.set_attr(module, "float_info", Value::Object(value))
}

fn initialize_class(heap: &Heap) -> RuntimeResult<ObjectHandle> {
    let class = tuple_info_type(heap, "float_info", FIELDS, TYPE_DOC, representation)?;
    let _class = heap.root(Value::Object(class))?;
    let constructor = heap.builtin_function(NativeFunction {
        code: construct,
        environment: Some(class),
        metadata: FunctionMetadata {
            name: "__new__".into(),
            qualname: "float_info.__new__".into(),
            module: "sys".into(),
            signature: Signature { varargs: Some("args".into()), varkw: Some("kwargs".into()), ..Default::default() },
            ..Default::default()
        },
    })?;
    let _constructor = heap.root(Value::Object(constructor))?;
    heap.bind_builtin_receiver(constructor, Value::Object(class))?;
    heap.set_function_attribute(constructor, "__module__", Value::None)?;
    heap.store_native_method_doc(constructor, Some("Create and return a new object.  See help(type) for accurate signature.".into()))?;
    heap.store_native_method_text_signature(constructor, Some("($type, *args, **kwargs)".into()))?;
    heap.set_attr(class, "__new__", Value::Object(constructor))?;
    let reduce = heap.method_descriptor(class, "__reduce__", None, reduce)?;
    heap.set_attr(class, "__reduce__", Value::Object(reduce))?;
    let replace = heap.method_descriptor(class, "__replace__", Some("Return a copy of the structure with new values for the specified fields."), replace)?;
    heap.set_attr(class, "__replace__", Value::Object(replace))?;
    heap.cache_native_class(CLASS, class)?;
    Ok(class)
}

fn representation(heap: &mut Heap, environment: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    tuple_info_repr(heap, environment, CLASS, FIELDS)
}

fn construct(heap: &mut Heap, environment: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let class = environment.expect("native float_info class");
    let Some((receiver, positional)) = call.varargs.split_first() else {
        return Err(RuntimeError::TypeError(format!("{CLASS}.__new__(): not enough arguments")));
    };
    if *receiver != Value::Object(class) {
        let Some(receiver) = receiver.object().filter(|handle| heap.kind(*handle) == Ok(ObjectKind::Type)) else {
            let name = heap.type_metadata(heap.type_of(receiver)?)?.name;
            return Err(RuntimeError::TypeError(format!("{CLASS}.__new__(X): X is not a type object ({name})")));
        };
        let name = heap.type_metadata(receiver)?.name;
        return Err(RuntimeError::TypeError(format!("{CLASS}.__new__({name}): {name} is not a subtype of {CLASS}")));
    }
    let has_dict = positional.len() > 1 || call.varkw.iter().any(|(name, _)| name == "dict");
    let arguments = CallArgs { arguments: positional.iter().cloned().map(Argument::Positional)
        .chain(call.varkw.into_iter().map(|(name, value)| Argument::Keyword(name, value))).collect() };
    let bound = Signature {
        parameters: vec![
            Parameter::required("sequence", ParameterKind::PositionalOrKeyword),
            Parameter::defaulted("dict", ParameterKind::PositionalOrKeyword, Value::None),
        ],
        ..Default::default()
    }.bind(&arguments).map_err(|error| RuntimeError::TypeError(match error {
        BindError::MissingRequired(_) => "structseq() missing required argument 'sequence' (pos 1)".into(),
        BindError::TooManyPositional { supplied, .. } => format!("structseq() takes at most 2 arguments ({supplied} given)"),
        BindError::UnexpectedKeyword(name) => format!("structseq() got an unexpected keyword argument '{name}'"),
        BindError::MultipleValues(name) => format!("argument for structseq() given by name ('{name}') and position ({})", if name == "sequence" { 1 } else { 2 }),
        other => format!("{other:?}"),
    }))?;
    let dictionary = bound.get("dict").expect("bound dictionary");
    let dictionary = dictionary.object().filter(|object| heap.kind(*object) == Ok(ObjectKind::Dict));
    if has_dict && dictionary.is_none() {
        return Err(RuntimeError::TypeError(format!("{CLASS}() takes a dict as second arg, if any")));
    }
    let sequence = bound.get("sequence").expect("bound sequence").clone();
    let iterator = get_iterator(heap, sequence.clone())?;
    iterable_length_hint(heap, &sequence)?;
    let mut items = Vec::new();
    while let Some(item) = iterator_next(heap, &iterator.get()?)? {
        items.push(item);
    }
    if items.len() != FIELDS.len() {
        return Err(RuntimeError::TypeError(format!(
            "{CLASS}() takes a {}-sequence ({}-sequence given)", FIELDS.len(), items.len(),
        )));
    }
    if let Some(dictionary) = dictionary && heap.dict_len(dictionary)? != 0 {
        return Err(RuntimeError::TypeError(format!("{CLASS}() got duplicate or unexpected field name(s)")));
    }
    let values = items.iter().map(RootGuard::get).collect::<RuntimeResult<_>>()?;
    Ok(Value::Object(heap.tuple_subtype(class, values)?))
}

fn reduce(heap: &mut Heap, environment: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError("float_info.__reduce__() takes no keyword arguments".into()));
    }
    if !call.varargs.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "float_info.__reduce__() takes no arguments ({} given)", call.varargs.len(),
        )));
    }
    let class = heap.cached_native_class(CLASS)?.expect("native float_info class");
    let values = tuple_info_items(heap, environment, CLASS, FIELDS.len())?;
    let sequence = heap.root(Value::Object(heap.tuple(values)?))?;
    let dictionary = heap.root(Value::Object(heap.dict()?))?;
    let args = heap.root(Value::Object(heap.tuple(vec![sequence.get()?, dictionary.get()?])?))?;
    Ok(Value::Object(heap.tuple(vec![Value::Object(class), args.get()?])?))
}

fn replace(heap: &mut Heap, environment: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    if !call.varargs.is_empty() {
        return Err(RuntimeError::TypeError("__replace__() takes no positional arguments".into()));
    }
    let mut values = tuple_info_items(heap, environment, CLASS, FIELDS.len())?;
    let mut unexpected = Vec::new();
    for (name, value) in call.varkw {
        match FIELDS.iter().position(|(field, _)| *field == name) {
            Some(index) => values[index] = value,
            None => unexpected.push(Value::from(name)),
        }
    }
    if !unexpected.is_empty() {
        let names = Value::Object(heap.list(unexpected)?);
        return Err(RuntimeError::TypeError(format!(
            "Got unexpected field name(s): {}", representation_value(heap, &names)?,
        )));
    }
    let class = heap.cached_native_class(CLASS)?.expect("native float_info class");
    Ok(Value::Object(heap.tuple_subtype(class, values)?))
}
