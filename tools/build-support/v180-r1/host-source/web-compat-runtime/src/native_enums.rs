//! Finite native IntEnum layout and canonical annotationlib.Format.
//! Arbitrary Enum source declarations are a separate compiler/runtime gate.
use crate::*;
use num_bigint::BigInt;
use num_traits::{ToPrimitive, Zero};
#[derive(Clone, Debug)]
pub struct NativeIntEnumInfo {
    pub class: ObjectHandle,
    pub integer: BigInt,
    pub dictionary: ObjectHandle,
}
impl NativeIntEnumInfo {
    pub(crate) fn edges(&self) -> Vec<Value> {
        vec![Value::Object(self.class), Value::Object(self.dictionary)]
    }
}
impl Heap {
    pub fn native_integer(&self, value: &Value) -> RuntimeResult<Option<BigInt>> {
        self.validate(value)?;
        Ok(match value {
            Value::Int(value) => Some(value.clone()),
            Value::Bool(value) => Some(u8::from(*value).into()),
            Value::Object(handle) if self.kind(*handle)? == ObjectKind::IntEnumMember => {
                Some(self.int_enum_info(*handle)?.integer)
            }
            Value::Object(handle) if self.kind(*handle)? == ObjectKind::IntSubclass => {
                Some(self.integer_subclass_info(*handle)?.integer)
            }
            _ => None,
        })
    }
    fn native_enum_class(
        &self,
        key: &'static str,
        name: &str,
        bases: Vec<ObjectHandle>,
        meta: ObjectHandle,
    ) -> RuntimeResult<ObjectHandle> {
        if let Some(class) = self.cached_native_class(key)? {
            return Ok(class);
        }
        let class = self.type_object(TypeMetadata {
            name: name.into(),
            module: "enum".into(),
            bases,
        })?;
        let _class = self.root(Value::Object(class))?;
        self.set_metaclass(class, Some(meta))?;
        self.cache_native_class(key, class)?;
        Ok(class)
    }
    fn native_enum_function(
        &self,
        owner: ObjectHandle,
        name: &str,
        code: NativeCode,
    ) -> RuntimeResult<ObjectHandle> {
        let function = self.function(NativeFunction {
            code,
            environment: None,
            metadata: FunctionMetadata {
                name: name.into(),
                qualname: format!("{}.{name}", self.type_qualname(owner)?),
                module: "enum".into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    varkw: Some("kwargs".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        self.set_attr(owner, name, Value::Object(function))?;
        Ok(function)
    }
    pub fn native_int_enum_type(&self) -> RuntimeResult<ObjectHandle> {
        if let Some(class) = self.cached_native_class("enum.IntEnum")? {
            return Ok(class);
        }
        let meta = self.native_enum_class(
            "enum.EnumType",
            "EnumType",
            vec![self.builtin_type(BuiltinType::Type)?],
            self.builtin_type(BuiltinType::Type)?,
        )?;
        for (name, code) in [
            ("__call__", enum_call as NativeCode),
            ("__new__", enum_new_unavailable as NativeCode),
            ("__getitem__", enum_getitem),
            ("__repr__", enum_class_repr),
            ("__len__", enum_len),
            ("__iter__", enum_iter),
        ] {
            self.native_enum_function(meta, name, code)?;
        }
        let getter = self.native_enum_function(meta, "_native_members", enum_members)?;
        self.remove_attr(meta, "_native_members")?;
        let mut facade = self.clone();
        let members =
            facade.property(Value::Object(getter), Value::None, Value::None, Value::None)?;
        self.set_attr(meta, "__members__", Value::Object(members))?;
        let enumeration = self.native_enum_class(
            "enum.Enum",
            "Enum",
            vec![self.builtin_type(BuiltinType::Object)?],
            meta,
        )?;
        self.native_enum_function(enumeration, "__repr__", enum_member_repr)?;
        self.native_enum_function(enumeration, "__new__", enum_new_unavailable)?;
        let repr = self.native_enum_class("enum.ReprEnum", "ReprEnum", vec![enumeration], meta)?;
        let integer = self.builtin_type(BuiltinType::Int)?;
        self.initialize_int_enum_numeric_slots(integer)?;
        let class = self.native_enum_class("enum.IntEnum", "IntEnum", vec![integer, repr], meta)?;
        self.set_attr(
            class,
            "__repr__",
            self.get_attr(enumeration, "__repr__")?
                .expect("installed Enum repr"),
        )?;
        self.set_attr(
            class,
            "__str__",
            self.get_attr(integer, "__repr__")?.expect("installed repr"),
        )?;
        self.set_attr(
            class,
            "__format__",
            self.get_attr(integer, "__format__")?
                .expect("installed format"),
        )?;
        Ok(class)
    }
    /// Host factory for a closed, explicitly declared enum. It does not execute
    /// Python EnumType declaration machinery or guess user metaclass semantics.
    pub fn int_enum_type(
        &self,
        module: &str,
        name: &str,
        members: Vec<(String, BigInt)>,
    ) -> RuntimeResult<ObjectHandle> {
        let base = self.native_int_enum_type()?;
        let class = self.type_object(TypeMetadata {
            name: name.into(),
            module: module.into(),
            bases: vec![base],
        })?;
        let _class = self.root(Value::Object(class))?;
        self.set_metaclass(class, self.metaclass(base)?)?;
        let names = self.list(vec![])?;
        let _names = self.root(Value::Object(names))?;
        let map = self.dict()?;
        let _map = self.root(Value::Object(map))?;
        let values = self.dict()?;
        let _values = self.root(Value::Object(values))?;
        self.set_attr(class, "_member_names_", Value::Object(names))?;
        self.set_attr(class, "_member_map_", Value::Object(map))?;
        self.set_attr(class, "_value2member_map_", Value::Object(values))?;
        for (name, integer) in members {
            if self.dict_get(map, &Value::from(name.clone()))?.is_some() {
                return Err(RuntimeError::TypeError(format!("{name:?} already defined")));
            }
            let member =
                if let Some(existing) = self.dict_get(values, &Value::Int(integer.clone()))? {
                    existing
                } else {
                    let dictionary = self.dict()?;
                    let _dictionary = self.root(Value::Object(dictionary))?;
                    self.dict_set(
                        dictionary,
                        Value::from("_value_"),
                        Value::Int(integer.clone()),
                    )?;
                    self.dict_set(dictionary, Value::from("_name_"), Value::from(name.clone()))?;
                    self.dict_set(
                        dictionary,
                        Value::from("__objclass__"),
                        Value::Object(class),
                    )?;
                    self.dict_set(
                        dictionary,
                        Value::from("_sort_order_"),
                        Value::from(self.list_len(names)? as i64),
                    )?;
                    let member = Value::Object(self.allocate_int_enum(NativeIntEnumInfo {
                        class,
                        integer: integer.clone(),
                        dictionary,
                    })?);
                    self.list_append(names, Value::from(name.clone()))?;
                    self.dict_set(values, Value::Int(integer), member.clone())?;
                    member
                };
            self.dict_set(map, Value::from(name.clone()), member.clone())?;
            self.set_attr(class, name, member)?;
        }
        Ok(class)
    }
    pub fn annotation_format_type(&self) -> RuntimeResult<ObjectHandle> {
        if let Some(class) = self.cached_native_class("annotationlib.Format")? {
            return Ok(class);
        }
        let class = self.int_enum_type(
            "annotationlib",
            "Format",
            [
                ("VALUE", 1),
                ("VALUE_WITH_FAKE_GLOBALS", 2),
                ("FORWARDREF", 3),
                ("STRING", 4),
            ]
            .into_iter()
            .map(|(name, value)| (name.into(), BigInt::from(value)))
            .collect(),
        )?;
        self.cache_native_class("annotationlib.Format", class)?;
        Ok(class)
    }
    pub fn annotation_format(&self, value: i64) -> RuntimeResult<ObjectHandle> {
        let class = self.annotation_format_type()?;
        let map = self
            .get_attr(class, "_value2member_map_")?
            .and_then(|value| value.object())
            .expect("native enum map");
        self.dict_get(map, &Value::from(value))?
            .and_then(|value| value.object())
            .ok_or_else(|| RuntimeError::ValueError(format!("{value} is not a valid Format")))
    }
    pub(crate) fn int_enum_attribute(
        &mut self,
        handle: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let info = self.int_enum_info(handle)?;
        let receiver = Value::Object(handle);
        let _root = self.root(receiver.clone())?;
        let candidate = self.lookup_type_attr(info.class, name)?;
        if let Some(value) = &candidate {
            if self.has_get(value)? && self.is_data(value)? {
                return self.descriptor_get(value.clone(), Some(receiver), info.class);
            }
        }
        if candidate.is_none() && matches!(name, "name" | "value") {
            return self
                .dict_get(
                    info.dictionary,
                    &Value::from(if name == "name" { "_name_" } else { "_value_" }),
                )?
                .map(|value| self.root(value))
                .unwrap_or_else(|| {
                    Err(RuntimeError::AttributeMissing {
                        object: handle,
                        name: name.into(),
                    })
                });
        }
        if let Some(value) = self.dict_get(info.dictionary, &Value::from(name))? {
            return self.root(value);
        }
        if let Some(value) = candidate {
            return self.descriptor_get(value, Some(receiver), info.class);
        }
        match name {
            "__class__" => self.root(Value::Object(info.class)),
            "__dict__" => self.root(Value::Object(info.dictionary)),
            _ => Err(RuntimeError::AttributeMissing {
                object: handle,
                name: name.into(),
            }),
        }
    }
    pub(crate) fn int_enum_numeric_key(&self, handle: ObjectHandle) -> RuntimeResult<Value> {
        let info = self.int_enum_info(handle)?;
        let integer = self.builtin_type(BuiltinType::Int)?;
        for name in ["__eq__", "__hash__"] {
            if self.lookup_type_attr(info.class, name)? != self.get_attr(integer, name)? {
                return Err(RuntimeError::Unsupported(
                    "custom IntEnum dictionary equality or hashing is not implemented",
                ));
            }
        }
        Ok(Value::Int(info.integer))
    }
    pub(crate) fn initialize_int_enum_numeric_slots(&self, class: ObjectHandle) -> RuntimeResult<()> {
        for (name, code) in INT_SLOTS {
            if self.get_attr(class, name)?.is_none() {
                let descriptor = self.slot_wrapper_descriptor(class, name, None, *code)?;
                self.set_attr(class, *name, Value::Object(descriptor))?;
            }
        }
        if self.get_attr(class, "__format__")?.is_none() {
            let descriptor = self.method_descriptor(class, "__format__", None, int_format)?;
            self.set_attr(class, "__format__", Value::Object(descriptor))?;
        }
        Ok(())
    }
}
fn enum_new_unavailable(
    _: &mut Heap,
    _: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    Err(RuntimeError::Unsupported(
        "native Enum declaration/allocation requires the explicit IntEnum factory",
    ))
}
fn enum_class(call: &BoundCall) -> RuntimeResult<ObjectHandle> {
    call.varargs
        .first()
        .and_then(Value::object)
        .ok_or_else(|| RuntimeError::TypeError("expected enum class".into()))
}
fn enum_map(heap: &Heap, class: ObjectHandle, name: &str) -> RuntimeResult<ObjectHandle> {
    heap.get_attr(class, name)?
        .and_then(|value| value.object())
        .ok_or_else(|| {
            RuntimeError::TypeError(format!(
                "<enum '{}'> has no members defined",
                heap.type_metadata(class)
                    .map(|m| m.name)
                    .unwrap_or_default()
            ))
        })
}
fn enum_call(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let class = enum_class(&call)?;
    let map = enum_map(heap, class, "_value2member_map_")?;
    let value = match (call.varargs.as_slice(), call.varkw.as_slice()) {
        ([_, value], []) => value.clone(),
        ([_], [(name, value)]) if name == "value" => value.clone(),
        _ => {
            return Err(RuntimeError::Unsupported(
                "functional Enum declarations and extended EnumType constructor arguments are not implemented",
            ));
        }
    };
    if let Some(value) = self_value(heap, &value, class)? {
        return Ok(value);
    }
    if let Some(member) = heap.dict_get(map, &value)? {
        return Ok(member);
    }
    Err(RuntimeError::ValueError(format!(
        "{} is not a valid {}",
        crate::representation_value(heap, &value)?,
        heap.type_metadata(class)?.name
    )))
}
fn self_value(heap: &Heap, value: &Value, class: ObjectHandle) -> RuntimeResult<Option<Value>> {
    Ok(
        if value
            .object()
            .is_some_and(|h| heap.kind(h) == Ok(ObjectKind::IntEnumMember))
            && heap.type_of(value)? == class
        {
            Some(value.clone())
        } else {
            None
        },
    )
}
fn enum_getitem(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let class = enum_class(&call)?;
    let [_, key] = call.varargs.as_slice() else {
        return Err(RuntimeError::TypeError(
            "EnumType.__getitem__ requires a name".into(),
        ));
    };
    heap.dictionary_subscript(enum_map(heap, class, "_member_map_")?, key.clone())
}
fn enum_members(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::Object(heap.mapping_proxy(enum_map(
        heap,
        enum_class(&call)?,
        "_member_map_",
    )?)?))
}
fn enum_len(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::from(
        heap.list_items(enum_map(heap, enum_class(&call)?, "_member_names_")?)?
            .len() as i64,
    ))
}
fn enum_iter(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Err(RuntimeError::Unsupported(
        "native EnumType iteration requires its source-port generator and is not implemented",
    ))
}
fn enum_class_repr(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    Ok(Value::from(format!(
        "<enum '{}'>",
        heap.type_metadata(enum_class(&call)?)?.name
    )))
}
fn enum_member_repr(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let handle = enum_class(&call)?;
    let info = heap.int_enum_info(handle)?;
    let name = heap
        .dict_get(info.dictionary, &Value::from("_name_"))?
        .unwrap_or(Value::None);
    let value = heap
        .dict_get(info.dictionary, &Value::from("_value_"))?
        .unwrap_or(Value::None);
    Ok(Value::from(format!(
        "<{}.{}: {}>",
        heap.type_metadata(info.class)?.name,
        crate::string_value(heap, &name)?,
        crate::representation_value(heap, &value)?
    )))
}
fn numeric_receiver(
    heap: &Heap,
    env: Option<ObjectHandle>,
    call: &BoundCall,
    count: usize,
) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() || call.varargs.len() != count {
        return Err(RuntimeError::TypeError(
            "native int slot received incompatible arguments".into(),
        ));
    }
    let receiver = heap.native_method_receiver(env)?;
    heap.native_integer(&receiver)?
        .map(Value::Int)
        .ok_or(RuntimeError::Unsupported(
            "native int slot receiver requires an actual integer layout",
        ))
}
fn numeric_operand(heap: &Heap, value: &Value) -> RuntimeResult<Option<Value>> {
    Ok(if let Some(integer) = heap.native_integer(value)? {
        Some(Value::Int(integer))
    } else if let Value::Float(_) = value {
        Some(value.clone())
    } else {
        None
    })
}
macro_rules! binary {
    ($function:ident,$operator:ident,$reverse:expr) => {
        fn $function(
            heap: &mut Heap,
            env: Option<ObjectHandle>,
            call: BoundCall,
        ) -> RuntimeResult<Value> {
            let receiver = numeric_receiver(heap, env, &call, 1)?;
            let Some(other) = numeric_operand(heap, &call.varargs[0])? else {
                return Ok(Value::NotImplemented);
            };
            let (a, b) = if $reverse {
                (other, receiver)
            } else {
                (receiver, other)
            };
            crate::binary_operation(heap, a, b, BinaryOperator::$operator)
        }
    };
}
binary!(int_add, Add, false);
binary!(int_radd, Add, true);
binary!(int_sub, Subtract, false);
binary!(int_rsub, Subtract, true);
binary!(int_mul, Multiply, false);
binary!(int_rmul, Multiply, true);
binary!(int_div, TrueDivide, false);
binary!(int_rdiv, TrueDivide, true);
binary!(int_floor, FloorDivide, false);
binary!(int_rfloor, FloorDivide, true);
binary!(int_mod, Modulo, false);
binary!(int_rmod, Modulo, true);
binary!(int_pow, Power, false);
binary!(int_rpow, Power, true);
binary!(int_or, BitOr, false);
binary!(int_ror, BitOr, true);
binary!(int_and, BitAnd, false);
binary!(int_rand, BitAnd, true);
binary!(int_xor, BitXor, false);
binary!(int_rxor, BitXor, true);
binary!(int_lshift, LeftShift, false);
binary!(int_rlshift, LeftShift, true);
binary!(int_rshift, RightShift, false);
binary!(int_rrshift, RightShift, true);
macro_rules! compare {
    ($function:ident,$operator:ident) => {
        fn $function(
            heap: &mut Heap,
            env: Option<ObjectHandle>,
            call: BoundCall,
        ) -> RuntimeResult<Value> {
            let receiver = numeric_receiver(heap, env, &call, 1)?;
            let Some(other) = numeric_operand(heap, &call.varargs[0])? else {
                return Ok(Value::NotImplemented);
            };
            crate::compare_values(heap, receiver, other, Comparison::$operator)
        }
    };
}
compare!(int_eq, Equal);
compare!(int_ne, NotEqual);
compare!(int_lt, Less);
compare!(int_le, LessEqual);
compare!(int_gt, Greater);
compare!(int_ge, GreaterEqual);
fn int_repr(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let value = numeric_receiver(heap, env, &call, 0)?;
    Ok(Value::from(crate::representation_value(heap, &value)?))
}
fn int_identity(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    numeric_receiver(heap, env, &call, 0)
}
fn int_bool(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::Bool(
        !heap
            .native_integer(&numeric_receiver(heap, env, &call, 0)?)?
            .expect("unwrapped")
            .is_zero(),
    ))
}
fn int_float(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::Float(
        heap.native_integer(&numeric_receiver(heap, env, &call, 0)?)?
            .expect("unwrapped")
            .to_f64()
            .filter(|f| f.is_finite())
            .ok_or_else(|| {
                RuntimeError::OverflowError("int too large to convert to float".into())
            })?,
    ))
}
fn int_neg(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    crate::negate(heap, numeric_receiver(heap, env, &call, 0)?)
}
fn int_invert(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    crate::invert(heap, numeric_receiver(heap, env, &call, 0)?)
}
fn int_format(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let value = numeric_receiver(heap, env, &call, 1)?;
    let Value::Unicode(spec) = &call.varargs[0] else {
        return Err(RuntimeError::TypeError(
            "__format__() argument must be str".into(),
        ));
    };
    if spec.is_empty(){return Ok(Value::from(crate::string_value(heap,&heap.native_method_receiver(env)?)?));}
    Ok(Value::from(crate::format_value(heap, &value, spec)?))
}
fn int_hash(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let n = heap
        .native_integer(&numeric_receiver(heap, env, &call, 0)?)?
        .expect("unwrapped");
    let modulus = (BigInt::from(1) << if usize::BITS == 64 { 61usize } else { 31usize }) - 1;
    let mut value = n % modulus;
    if value == BigInt::from(-1) {
        value = BigInt::from(-2);
    }
    Ok(Value::Int(value))
}
const INT_SLOTS: &[(&str, NativeCode)] = &[
    ("__add__", int_add),
    ("__radd__", int_radd),
    ("__sub__", int_sub),
    ("__rsub__", int_rsub),
    ("__mul__", int_mul),
    ("__rmul__", int_rmul),
    ("__truediv__", int_div),
    ("__rtruediv__", int_rdiv),
    ("__floordiv__", int_floor),
    ("__rfloordiv__", int_rfloor),
    ("__mod__", int_mod),
    ("__rmod__", int_rmod),
    ("__pow__", int_pow),
    ("__rpow__", int_rpow),
    ("__or__", int_or),
    ("__ror__", int_ror),
    ("__and__", int_and),
    ("__rand__", int_rand),
    ("__xor__", int_xor),
    ("__rxor__", int_rxor),
    ("__lshift__", int_lshift),
    ("__rlshift__", int_rlshift),
    ("__rshift__", int_rshift),
    ("__rrshift__", int_rrshift),
    ("__eq__", int_eq),
    ("__ne__", int_ne),
    ("__lt__", int_lt),
    ("__le__", int_le),
    ("__gt__", int_gt),
    ("__ge__", int_ge),
    ("__repr__", int_repr),
    ("__bool__", int_bool),
    ("__index__", int_identity),
    ("__int__", int_identity),
    ("__float__", int_float),
    ("__neg__", int_neg),
    ("__pos__", int_identity),
    ("__invert__", int_invert),
    ("__hash__", int_hash),
];
