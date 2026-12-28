//! Actual reverse traversal, using the special method before sequence fallback.
use crate::iterators::{IteratorKind, IteratorState};
use crate::*;

impl Heap {
    pub(crate) fn construct_reversed(&mut self, arguments: &CallArgs) -> RuntimeResult<RootGuard> {
        if arguments
            .arguments
            .iter()
            .any(|argument| matches!(argument, Argument::Keyword(..)))
        {
            return Err(RuntimeError::TypeError(
                "reversed() takes no keyword arguments".into(),
            ));
        }
        if arguments.arguments.len() != 1 {
            return Err(RuntimeError::TypeError(format!(
                "reversed expected 1 argument, got {}",
                arguments.arguments.len()
            )));
        }
        let Argument::Positional(source) = &arguments.arguments[0] else {
            unreachable!()
        };
        self.reverse_value(source.clone())
    }
    pub(crate) fn reverse_value(&mut self, source: Value) -> RuntimeResult<RootGuard> {
        let _source = self.root(source.clone())?;
        let class = self.type_of(&source)?;
        if let Some(method) = self.lookup_type_attr(class, "__reversed__")? {
            if method == Value::None {
                return Err(not_reversible(self, &source)?);
            }
            let bound = self.descriptor_get(method, Some(source), class)?;
            // CPython permits an arbitrary result from an explicit special
            // method; only the sequence fallback constructs an iterator.
            return self.call_value(bound.get()?, CallArgs::default());
        }
        let native_sequence = match &source {
            Value::Unicode(_) | Value::Bytes(_) => true,
            Value::Object(h) => matches!(
                self.kind(*h)?,
                ObjectKind::Tuple
                    | ObjectKind::StatResult
                    | ObjectKind::TimeStruct
                    | ObjectKind::SysFlags
                    | ObjectKind::ByteArray
            ),
            _ => false,
        };
        if !native_sequence && self.lookup_type_attr(class, "__getitem__")?.is_none() {
            return Err(not_reversible(self, &source)?);
        }
        if !native_sequence && self.lookup_type_attr(class, "__len__")?.is_none() {
            return Err(RuntimeError::TypeError(format!(
                "object of type '{}' has no len()",
                crate::async_protocol::type_name(self, &source)?
            )));
        }
        let size = length(self, &source)?;
        let iterator = self.native_iterator(IteratorState {
            source: Some(source),
            index: size,
            kind: IteratorKind::ReverseSequence,
        })?;
        self.root(Value::Object(iterator))
    }
    pub(crate) fn initialize_reversed_type(
        &self,
        kind: BuiltinType,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        if kind == BuiltinType::List {
            let method = self.method_descriptor(class, "__reversed__", None, list_reversed)?;
            self.set_attr(class, "__reversed__", Value::Object(method))?;
        }
        if kind == BuiltinType::Dict {
            let method = self.method_descriptor(class, "__reversed__", None, dict_reversed)?;
            self.set_attr(class, "__reversed__", Value::Object(method))?;
        }
        if kind == BuiltinType::Reversed {
            let new = self.builtin_function(NativeFunction {
                code: reversed_new,
                environment: None,
                metadata: FunctionMetadata {
                    name: "__new__".into(),
                    qualname: "reversed.__new__".into(),
                    module: "builtins".into(),
                    signature: Signature {
                        varargs: Some("args".into()),
                        varkw: Some("kwargs".into()),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            })?;
            self.bind_builtin_receiver(new, Value::Object(class))?;
            self.set_attr(class, "__new__", Value::Object(new))?;
        }
        Ok(())
    }
}
fn not_reversible(heap: &Heap, source: &Value) -> RuntimeResult<RuntimeError> {
    Ok(RuntimeError::TypeError(format!(
        "'{}' object is not reversible",
        crate::async_protocol::type_name(heap, source)?
    )))
}
fn list_reversed(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if !call.varargs.is_empty() || !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "list.__reversed__() takes no arguments".into(),
        ));
    }
    let receiver = heap.native_method_receiver(environment)?;
    let source = receiver
        .object()
        .filter(|h| heap.kind(*h) == Ok(ObjectKind::List))
        .ok_or_else(|| RuntimeError::TypeError("expected list receiver".into()))?;
    heap.native_iterator(IteratorState {
        source: Some(receiver),
        index: heap.list_len(source)?,
        kind: IteratorKind::ListReverse,
    })
    .map(Value::Object)
}
fn reversed_new(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let Some(first) = call.varargs.first() else {
        return Err(RuntimeError::TypeError(
            "reversed.__new__(): not enough arguments".into(),
        ));
    };
    let Some(class) = first
        .object()
        .filter(|h| heap.kind(*h) == Ok(ObjectKind::Type))
    else {
        return Err(RuntimeError::TypeError(
            "reversed.__new__(X): X is not a type object".into(),
        ));
    };
    let base = heap.builtin_type(BuiltinType::Reversed)?;
    if class != base {
        if heap.is_subclass(class, base)? {
            return Err(RuntimeError::Unsupported(
                "native reversed subtype allocation is not implemented",
            ));
        }
        return Err(RuntimeError::TypeError(format!(
            "reversed.__new__({0}): {0} is not a subtype of reversed",
            heap.type_metadata(class)?.name
        )));
    }
    let arguments = CallArgs {
        arguments: call
            .varargs
            .into_iter()
            .skip(1)
            .map(Argument::Positional)
            .chain(
                call.varkw
                    .into_iter()
                    .map(|(name, value)| Argument::Keyword(name, value)),
            )
            .collect(),
    };
    heap.construct_reversed(&arguments)?.get()
}
fn dict_reversed(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if !call.varargs.is_empty() || !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "dict.__reversed__() takes no arguments".into(),
        ));
    }
    let source = heap
        .native_method_receiver(environment)?
        .object()
        .filter(|h| heap.kind(*h) == Ok(ObjectKind::Dict))
        .ok_or_else(|| RuntimeError::TypeError("expected dict receiver".into()))?;
    let view = heap.root(Value::Object(
        heap.dictionary_view(source, DictionaryViewKind::Keys)?,
    ))?;
    heap.dictionary_view_iterator(view.get()?.object().unwrap(), true)?
        .get()
}
