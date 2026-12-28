//! Immutable native Unicode subtype values with actual class/dictionary/slots.
use crate::iterators::{IteratorKind, IteratorState};
use crate::*;
#[path = "native_unicode/arguments.rs"]
mod arguments;
mod attribute_names;
pub(crate) fn intrinsic_unicode_attribute(name: &str) -> bool {
    attribute_names::OWN.binary_search(&name).is_ok()
}
pub(crate) fn known_unicode_attribute(name: &str) -> bool {
    attribute_names::ALL.binary_search(&name).is_ok()
}

impl Heap {
    pub(crate) fn unicode_add_is_canonical(&self, value: &Value) -> RuntimeResult<bool> {
        let handle = match value {
            Value::Unicode(_) => return Ok(true),
            Value::Object(handle) if self.kind(*handle)? == ObjectKind::UnicodeSubclass => *handle,
            _ => return Ok(false),
        };
        let base = self.builtin_type(BuiltinType::Str)?;
        Ok(self.lookup_type_attr(self.instance_class(handle)?, "__add__")?
            == self.get_attr(base, "__add__")?)
    }

    pub(crate) fn concat_unicode(&self, left: &Value, right: &Value) -> RuntimeResult<Value> {
        let left_text = self.native_unicode(left)?.ok_or_else(|| {
            RuntimeError::TypeError("str descriptor requires Unicode data".into())
        })?;
        let Some(right_text) = self.native_unicode(right)? else {
            let name = if right
                .object()
                .is_some_and(|handle| self.kind(handle) == Ok(ObjectKind::Template))
            {
                crate::templates::qualified_type_name(self, right)?
            } else {
                self.type_metadata(self.type_of(right)?)?.name
            };
            return Err(RuntimeError::TypeError(format!(
                "can only concatenate str (not \"{name}\") to str"
            )));
        };
        if let (Value::Unicode(left), Value::Unicode(right)) = (left, right) {
            if left.is_empty() {
                return Ok(Value::Unicode(right.clone()));
            }
            if right.is_empty() {
                return Ok(Value::Unicode(left.clone()));
            }
        }
        Ok(Value::from(format!("{left_text}{right_text}")))
    }

    pub(crate) fn construct_str(
        &mut self,
        class: ObjectHandle,
        args: &CallArgs,
    ) -> RuntimeResult<RootGuard> {
        match args.arguments.as_slice() {
            [] => return self.root(self.unicode_construct(class, None)?),
            [Argument::Positional(value)] => {
                return self.root(self.unicode_construct(class, Some(value.clone()))?);
            }
            _ => {}
        }
        let call = Signature {
            varargs: Some("args".into()),
            varkw: Some("kwargs".into()),
            ..Default::default()
        }
        .bind(args)?;
        let arguments = arguments::parse(self, &call.varargs, &call.varkw)?;
        let value = self.unicode_from_arguments(class, arguments)?;
        self.root(value)
    }

    fn unicode_from_arguments(
        &mut self,
        class: ObjectHandle,
        arguments: arguments::UnicodeArguments,
    ) -> RuntimeResult<Value> {
        let object = match (arguments.object, arguments.decoding) {
            (Some(value), Some((encoding, errors))) => Some(crate::native_codecs::decode_text(
                self, &value, &encoding, errors,
            )?),
            (value, _) => value,
        };
        self.unicode_construct(class, object)
    }

    pub(crate) fn unicode_dictionary_key(&self, handle: ObjectHandle) -> RuntimeResult<Value> {
        let class = self.instance_class(handle)?;
        let string = self.builtin_type(BuiltinType::Str)?;
        for owner in self.type_mro(class)? {
            if owner == string {
                break;
            }
            if self.get_attr(owner, "__hash__")? == Some(Value::None) {
                return Err(RuntimeError::TypeError(format!(
                    "unhashable type: '{}'",
                    self.type_metadata(class)?.name
                )));
            }
            if self.get_attr(owner, "__hash__")?.is_some()
                || self.get_attr(owner, "__eq__")?.is_some()
            {
                return Err(RuntimeError::Unsupported(
                    "custom Unicode subtype dictionary hashing/equality is not implemented",
                ));
            }
        }
        Ok(Value::Unicode(
            self.native_unicode(&Value::Object(handle))?
                .expect("Unicode subtype"),
        ))
    }
    pub(crate) fn unicode_construct(
        &self,
        class: ObjectHandle,
        object: Option<Value>,
    ) -> RuntimeResult<Value> {
        let _class = self.root(Value::Object(class))?;
        let converted = match object {
            None => Value::from(""),
            Some(Value::Unicode(text)) => Value::Unicode(text),
            Some(value) => crate::formatting::string_result(self, &value)?,
        };
        if class == self.builtin_type(BuiltinType::Str)? {
            return Ok(converted);
        }
        let text = self.native_unicode(&converted)?.ok_or_else(|| {
            RuntimeError::TypeError("native str conversion returned non-Unicode data".into())
        })?;
        self.allocate_unicode_subclass(class, text)
            .map(Value::Object)
    }
    pub(crate) fn initialize_unicode_subclass_type(
        &self,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        let function = self.builtin_function(NativeFunction {
            code: unicode_new,
            environment: None,
            metadata: FunctionMetadata {
                name: "__new__".into(),
                qualname: "str.__new__".into(),
                module: "builtins".into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    varkw: Some("kwargs".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        let _function = self.root(Value::Object(function))?;
        self.bind_builtin_receiver(function, Value::Object(class))?;
        self.set_function_attribute(function, "__module__", Value::None)?;
        self.store_native_method_doc(
            function,
            Some("Create and return a new object.  See help(type) for accurate signature.".into()),
        )?;
        self.set_attr(class, "__new__", Value::Object(function))?;
        for (name, code, doc) in [
            ("__str__", unicode_str as NativeCode, "Return str(self)."),
            ("__add__", unicode_add, "Return self+value."),
            ("__repr__", unicode_repr, "Return repr(self)."),
            ("__len__", unicode_len, "Return len(self)."),
            ("__iter__", unicode_iter, "Implement iter(self)."),
            ("__getitem__", unicode_getitem, "Return self[key]."),
            ("__contains__", unicode_contains, "Return key in self."),
            ("__eq__", unicode_eq, "Return self==value."),
            ("__ne__", unicode_ne, "Return self!=value."),
            ("__lt__", unicode_lt, "Return self<value."),
            ("__le__", unicode_le, "Return self<=value."),
            ("__gt__", unicode_gt, "Return self>value."),
            ("__ge__", unicode_ge, "Return self>=value."),
        ] {
            let descriptor = self.slot_wrapper_descriptor(class, name, Some(doc), code)?;
            self.set_attr(class, name, Value::Object(descriptor))?;
        }
        let descriptor = self.method_descriptor(
            class,
            "__format__",
            Some("Return a formatted version of the string as described by format_spec."),
            unicode_format,
        )?;
        self.set_attr(class, "__format__", Value::Object(descriptor))
    }
}
fn unicode_new(
    heap: &mut Heap,
    _environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let (class, arguments) = arguments::parse_new(heap, &call)?;
    heap.unicode_from_arguments(class, arguments)
}
fn arity(call: &BoundCall, name: &str, count: usize) -> RuntimeResult<()> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "wrapper {name}() takes no keyword arguments"
        )));
    }
    if call.varargs.len() != count {
        return Err(RuntimeError::TypeError(format!(
            "expected {count} arguments, got {}",
            call.varargs.len()
        )));
    }
    Ok(())
}
fn receiver(
    heap: &Heap,
    environment: Option<ObjectHandle>,
) -> RuntimeResult<(Value, std::rc::Rc<str>)> {
    let receiver = heap.native_method_receiver(environment)?;
    let text = heap
        .native_unicode(&receiver)?
        .ok_or_else(|| RuntimeError::TypeError("str descriptor requires Unicode data".into()))?;
    Ok((receiver, text))
}
fn unicode_str(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    arity(&call, "__str__", 0)?;
    let (receiver, text) = receiver(heap, environment)?;
    // A subtype conversion creates a distinct exact Unicode object. Reusing
    // the subtype's Rc would incorrectly make separate conversions identical.
    Ok(if matches!(receiver, Value::Unicode(_)) {
        Value::Unicode(text)
    } else {
        Value::from(text.to_string())
    })
}
fn unicode_repr(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    arity(&call, "__repr__", 0)?;
    let (_, text) = receiver(heap, environment)?;
    Ok(Value::from(crate::ops::unicode_repr(&text)))
}
fn unicode_add(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    arity(&call, "__add__", 1)?;
    let left = heap.native_method_receiver(environment)?;
    heap.concat_unicode(&left, &call.varargs[0])
}
fn unicode_len(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    arity(&call, "__len__", 0)?;
    let (_, text) = receiver(heap, environment)?;
    Ok(Value::Int(text.chars().count().into()))
}
fn unicode_iter(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    arity(&call, "__iter__", 0)?;
    let (receiver, text) = receiver(heap, environment)?;
    heap.native_iterator(IteratorState {
        source: Some(receiver),
        index: 0,
        kind: IteratorKind::Unicode {
            ascii: text.is_ascii(),
        },
    })
    .map(Value::Object)
}
fn unicode_getitem(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    arity(&call, "__getitem__", 1)?;
    let (_, text) = receiver(heap, environment)?;
    get_item(heap, Value::Unicode(text), call.varargs[0].clone())
}
fn unicode_contains(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    arity(&call, "__contains__", 1)?;
    let (_, text) = receiver(heap, environment)?;
    let Some(part) = heap.native_unicode(&call.varargs[0])? else {
        return Err(RuntimeError::TypeError(format!(
            "'in <string>' requires string as left operand, not {}",
            heap.type_metadata(heap.type_of(&call.varargs[0])?)?.name
        )));
    };
    Ok(Value::Bool(text.contains(part.as_ref())))
}
fn unicode_format(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "str.__format__() takes no keyword arguments".into(),
        ));
    }
    if call.varargs.len() != 1 {
        return Err(RuntimeError::TypeError(format!(
            "str.__format__() takes exactly one argument ({} given)",
            call.varargs.len()
        )));
    }
    let (receiver, text) = receiver(heap, environment)?;
    let Some(spec) = heap.native_unicode(&call.varargs[0])? else {
        return Err(RuntimeError::TypeError(format!(
            "__format__() argument must be str, not {}",
            heap.type_metadata(heap.type_of(&call.varargs[0])?)?.name
        )));
    };
    if spec.is_empty() {
        return crate::formatting::string_result(heap, &receiver);
    }
    let name = heap.type_metadata(heap.type_of(&receiver)?)?.name;
    crate::formatting::format_unicode_payload(&text, &spec, &name).map(Value::from)
}
macro_rules! rich {
    ($name:ident,$slot:literal,$test:expr) => {
        fn $name(
            heap: &mut Heap,
            environment: Option<ObjectHandle>,
            call: BoundCall,
        ) -> RuntimeResult<Value> {
            arity(&call, $slot, 1)?;
            let (_, left) = receiver(heap, environment)?;
            let Some(right) = heap.native_unicode(&call.varargs[0])? else {
                return Ok(Value::NotImplemented);
            };
            Ok(Value::Bool(($test)(left.as_ref(), right.as_ref())))
        }
    };
}
rich!(unicode_eq, "__eq__", |left: &str, right: &str| left
    == right);
rich!(unicode_ne, "__ne__", |left: &str, right: &str| left
    != right);
rich!(unicode_lt, "__lt__", |left: &str, right: &str| left < right);
rich!(unicode_le, "__le__", |left: &str, right: &str| left
    <= right);
rich!(unicode_gt, "__gt__", |left: &str, right: &str| left > right);
rich!(unicode_ge, "__ge__", |left: &str, right: &str| left
    >= right);
