//! Numeric hash parameters on an immutable tuple payload.
use crate::member_descriptors::{MemberDescriptorInfo, MemberStorage};
use crate::*;

pub(crate) const CLASS: &str = "sys.hash_info";
pub(crate) const NUMERIC_HASH_BITS: i32 = 61;
pub(crate) const NUMERIC_HASH_MODULUS: i64 = (1i64 << NUMERIC_HASH_BITS) - 1;
pub(crate) const NUMERIC_HASH_INFINITY: i64 = 314_159;
pub(crate) const COMPLEX_HASH_IMAGINARY_MULTIPLIER: i64 = 1_000_003;

const FIELDS: &[(&str, &str)] = &[
    ("width", "width of the type used for hashing, in bits"),
    ("modulus", "prime number giving the modulus on which the hash function is based"),
    ("inf", "value to be used for hash of a positive infinity"),
    ("nan", "value to be used for hash of a nan"),
    ("imag", "multiplier used for the imaginary part of a complex number"),
    ("algorithm", "name of the algorithm for hashing of str, bytes and memoryviews"),
    ("hash_bits", "internal output size of hash algorithm"),
    ("seed_bits", "seed size of hash algorithm"),
    ("cutoff", "small string optimization cutoff"),
];

impl Heap {
    pub(crate) fn immutable_sys_tuple_info(&self, class: ObjectHandle) -> RuntimeResult<Option<&'static str>> {
        for name in [CLASS, crate::native_sys_float_info::CLASS] {
            if self.cached_native_class(name)? == Some(class) {
                return Ok(Some(name));
            }
        }
        Ok(None)
    }
}

pub(crate) fn install(heap: &Heap, module: ObjectHandle) -> RuntimeResult<()> {
    let class = if let Some(class) = heap.cached_native_class(CLASS)? {
        class
    } else {
        initialize_class(heap)?
    };
    let value = heap.tuple_subtype(
        class,
        vec![
            Value::from(i64::from(i64::BITS)),
            Value::from(NUMERIC_HASH_MODULUS),
            Value::from(NUMERIC_HASH_INFINITY),
            // Reserved compatibility field. NaN hashing uses object identity.
            Value::from(0),
            Value::from(COMPLEX_HASH_IMAGINARY_MULTIPLIER),
            Value::from("siphash13"),
            Value::from(64),
            Value::from(128),
            Value::from(0),
        ],
    )?;
    let _value = heap.root(Value::Object(value))?;
    heap.set_attr(module, "hash_info", Value::Object(value))
}

fn initialize_class(heap: &Heap) -> RuntimeResult<ObjectHandle> {
    let class = tuple_info_type(
        heap, "hash_info", FIELDS, "Parameters of the native numeric hash implementation.", representation,
    )?;
    let _class = heap.root(Value::Object(class))?;
    let empty_dict = heap.dict()?;
    let _empty_dict = heap.root(Value::Object(empty_dict))?;
    let constructor = heap.builtin_function(NativeFunction {
        code: construct,
        environment: None,
        metadata: FunctionMetadata {
            name: "__new__".into(),
            qualname: "hash_info.__new__".into(),
            module: "sys".into(),
            signature: Signature {
                parameters: vec![
                    Parameter::required("cls", ParameterKind::PositionalOnly),
                    Parameter::required("sequence", ParameterKind::PositionalOrKeyword),
                    Parameter::defaulted(
                        "dict",
                        ParameterKind::PositionalOrKeyword,
                        Value::Object(empty_dict),
                    ),
                ],
                ..Default::default()
            },
            ..Default::default()
        },
    })?;
    heap.set_attr(class, "__new__", Value::Object(constructor))?;
    heap.cache_native_class(CLASS, class)?;
    Ok(class)
}

pub(crate) fn tuple_info_type(
    heap: &Heap,
    name: &str,
    fields: &[(&str, &'static str)],
    doc: &str,
    representation: NativeCode,
) -> RuntimeResult<ObjectHandle> {
    let class = heap.type_object(TypeMetadata {
        name: name.into(),
        module: "sys".into(),
        bases: vec![heap.builtin_type(BuiltinType::Tuple)?],
    })?;
    let _class = heap.root(Value::Object(class))?;
    let namespace = heap.dict()?;
    let _namespace = heap.root(Value::Object(namespace))?;
    let empty = heap.tuple(Vec::new())?;
    heap.dict_set(namespace, Value::from("__slots__"), Value::Object(empty))?;
    heap.configure_type_slots(class, namespace)?;

    for (index, &(name, description)) in fields.iter().enumerate() {
        let descriptor = heap.allocate_member_descriptor(MemberDescriptorInfo {
            owner: class,
            name: name.into(),
            name_value: Value::from(name),
            storage: MemberStorage::TupleItem(index, description),
            qualname: None,
        })?;
        heap.set_attr(class, name, Value::Object(descriptor))?;
    }
    let field_names = heap.tuple(fields.iter().map(|(name, _)| Value::from(*name)).collect())?;
    let _field_names = heap.root(Value::Object(field_names))?;
    heap.set_attr(class, "__match_args__", Value::Object(field_names))?;
    for (name, count) in [
        ("n_fields", fields.len()),
        ("n_sequence_fields", fields.len()),
        ("n_unnamed_fields", 0),
    ] {
        heap.set_attr(class, name, Value::from(count as i64))?;
    }
    heap.set_attr(class, "__doc__", Value::from(doc))?;
    let repr = heap.slot_wrapper_descriptor(class, "__repr__", None, representation)?;
    heap.set_attr(class, "__repr__", Value::Object(repr))?;
    Ok(class)
}

pub(crate) fn tuple_info_items(
    heap: &Heap, environment: Option<ObjectHandle>, class: &str, count: usize,
) -> RuntimeResult<Vec<Value>> {
    let receiver = heap.native_method_receiver(environment)?.object().ok_or_else(|| {
        RuntimeError::TypeError(format!("expected {class}"))
    })?;
    let values = heap.tuple_items(receiver)?;
    if values.len() != count {
        return Err(RuntimeError::TypeError(format!("invalid {class} sequence")));
    }
    Ok(values)
}

fn representation(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    tuple_info_repr(heap, environment, CLASS, FIELDS)
}

pub(crate) fn tuple_info_repr(
    heap: &Heap, environment: Option<ObjectHandle>, class: &str, fields: &[(&str, &str)],
) -> RuntimeResult<Value> {
    let values = tuple_info_items(heap, environment, class, fields.len())?;
    let fields = fields
        .iter()
        .zip(values.iter())
        .map(|((name, _), value)| Ok(format!("{name}={}", representation_value(heap, value)?)))
        .collect::<RuntimeResult<Vec<_>>>()?;
    Ok(Value::from(format!("{class}({})", fields.join(", "))))
}

fn construct(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let class = heap.cached_native_class(CLASS)?.expect("native hash_info type");
    if call.get("cls") != Some(&Value::Object(class)) {
        return Err(RuntimeError::TypeError(format!("expected '{CLASS}' type")));
    }
    let sequence = call.get("sequence").expect("bound sequence").clone();
    let iterator = get_iterator(heap, sequence.clone())?;
    iterable_length_hint(heap, &sequence)?;
    let mut fields = Vec::new();
    while let Some(value) = iterator_next(heap, &iterator.get()?)? {
        fields.push(value);
    }
    let dict = call
        .get("dict")
        .and_then(Value::object)
        .filter(|&dict| heap.kind(dict) == Ok(ObjectKind::Dict))
        .ok_or_else(|| RuntimeError::TypeError(format!(
            "{CLASS}() takes a dict as second arg, if any",
        )))?;
    if fields.len() != FIELDS.len() {
        return Err(RuntimeError::TypeError(format!(
            "{CLASS}() takes a {}-sequence ({}-sequence given)",
            FIELDS.len(),
            fields.len(),
        )));
    }
    if heap.dict_len(dict)? != 0 {
        return Err(RuntimeError::TypeError(format!("{CLASS}() got unknown field name(s)")));
    }
    let values = fields.iter().map(RootGuard::get).collect::<RuntimeResult<_>>()?;
    Ok(Value::Object(heap.tuple_subtype(class, values)?))
}

