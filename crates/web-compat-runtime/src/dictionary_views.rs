//! Actual live dictionary views. Host snapshot APIs retain their old contract.
use crate::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DictionaryViewKind {
    Keys,
    Values,
    Items,
}
impl DictionaryViewKind {
    pub fn builtin(self) -> BuiltinType {
        match self {
            Self::Keys => BuiltinType::DictKeys,
            Self::Values => BuiltinType::DictValues,
            Self::Items => BuiltinType::DictItems,
        }
    }
    pub(crate) fn iterator_builtin(self, reverse: bool) -> BuiltinType {
        match (self, reverse) {
            (Self::Keys, false) => BuiltinType::DictKeyIterator,
            (Self::Values, false) => BuiltinType::DictValueIterator,
            (Self::Items, false) => BuiltinType::DictItemIterator,
            (Self::Keys, true) => BuiltinType::DictReverseKeyIterator,
            (Self::Values, true) => BuiltinType::DictReverseValueIterator,
            (Self::Items, true) => BuiltinType::DictReverseItemIterator,
        }
    }
}
pub(crate) fn dictionary_auxiliary_kind(kind: BuiltinType) -> bool {
    matches!(
        kind,
        BuiltinType::DictKeys
            | BuiltinType::DictValues
            | BuiltinType::DictItems
            | BuiltinType::DictKeyIterator
            | BuiltinType::DictValueIterator
            | BuiltinType::DictItemIterator
            | BuiltinType::DictReverseKeyIterator
            | BuiltinType::DictReverseValueIterator
            | BuiltinType::DictReverseItemIterator
    )
}
fn setlike(heap: &Heap, value: &Value) -> RuntimeResult<bool> {
    Ok(matches!(
        value.object().map(|h| heap.kind(h)).transpose()?,
        Some(
            ObjectKind::DictKeys | ObjectKind::DictItems | ObjectKind::Set | ObjectKind::FrozenSet
        )
    ))
}
fn equal(heap: &Heap, left: Value, right: Value) -> RuntimeResult<bool> {
    if left.object().is_some() && left.object() == right.object() {
        return Ok(true);
    }
    truthy(heap, &compare_values(heap, left, right, Comparison::Equal)?)
}
impl Heap {
    pub(crate) fn dictionary_proxy_view_method(
        &self,
        proxy: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let environment = self.tuple(vec![Value::Object(proxy), Value::from(name)])?;
        let method = self.builtin_function(NativeFunction {
            code: proxy_view_method,
            environment: Some(environment),
            metadata: FunctionMetadata {
                name: name.into(),
                qualname: format!("mappingproxy.{name}"),
                module: "builtins".into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    varkw: Some("kwargs".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        self.bind_builtin_receiver(method, Value::Object(proxy))?;
        let mut facade = self.clone();
        facade.set_attribute(Value::Object(method), "__module__", Value::None)?;
        self.root(Value::Object(method))
    }
    pub fn dictionary_view_len(&self, view: ObjectHandle) -> RuntimeResult<usize> {
        Ok(self
            .dictionary_view_metadata(self.dictionary_view_info(view)?.0)?
            .0)
    }
    pub fn dictionary_view_contains(
        &self,
        view: ObjectHandle,
        item: &Value,
    ) -> RuntimeResult<bool> {
        let _roots = [self.root(Value::Object(view))?, self.root(item.clone())?];
        let (dictionary, kind) = self.dictionary_view_info(view)?;
        match kind {
            DictionaryViewKind::Keys => Ok(self.dict_get(dictionary, item)?.is_some()),
            DictionaryViewKind::Items => {
                let Some(tuple) = item.object().filter(|h| {
                    matches!(
                        self.kind(*h),
                        Ok(ObjectKind::Tuple | ObjectKind::StatResult | ObjectKind::SysFlags | ObjectKind::TimeStruct)
                    )
                }) else {
                    return Ok(false);
                };
                let pair = self.tuple_items(tuple)?;
                if pair.len() != 2 {
                    return Ok(false);
                }
                match self.dict_get(dictionary, &pair[0])? {
                    Some(found) => {
                        let _found = self.root(found.clone())?;
                        equal(self, found, pair[1].clone())
                    }
                    None => Ok(false),
                }
            }
            DictionaryViewKind::Values => {
                let iterator = self.dictionary_view_iterator(view, false)?;
                while let Some(value) = iterator_next(self, &iterator.get()?)? {
                    if equal(self, value.get()?, item.clone())? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
        }
    }
    pub fn dictionary_view_iterator(
        &self,
        view: ObjectHandle,
        reverse: bool,
    ) -> RuntimeResult<RootGuard> {
        let (dictionary, kind) = self.dictionary_view_info(view)?;
        let (len, end) = self.dictionary_view_metadata(dictionary)?;
        let start = if reverse { end } else { 0 };
        let iterator = self.native_iterator(crate::iterators::IteratorState {
            source: Some(Value::Object(dictionary)),
            index: start,
            kind: crate::iterators::IteratorKind::DictView {
                kind,
                reverse,
                expected_len: len,
                remaining: len,
                failed: false,
            },
        })?;
        self.root(Value::Object(iterator))
    }
    pub(crate) fn dictionary_iterator_builtin(
        &self,
        iterator: ObjectHandle,
    ) -> RuntimeResult<Option<BuiltinType>> {
        Ok(match self.iterator_state(iterator)?.kind {
            crate::iterators::IteratorKind::Dict { .. } => Some(BuiltinType::DictKeyIterator),
            crate::iterators::IteratorKind::DictView { kind, reverse, .. } => {
                Some(kind.iterator_builtin(reverse))
            }
            _ => None,
        })
    }
    pub(crate) fn dictionary_view_attribute(
        &mut self,
        view: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let (dictionary, kind) = self.dictionary_view_info(view)?;
        let class = self.builtin_type(kind.builtin())?;
        if name == "__class__" {
            return self.root(Value::Object(class));
        }
        let _=dictionary;
        if let Some(value) = self.lookup_type_attr(class, name)? {
            return self.descriptor_get(value, Some(Value::Object(view)), class);
        }
        Err(RuntimeError::AttributeMissing {
            object: view,
            name: name.into(),
        })
    }
    pub(crate) fn dictionary_iterator_attribute(
        &mut self,
        iterator: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let class = self.builtin_type(self.dictionary_iterator_builtin(iterator)?.unwrap())?;
        if name == "__class__" {
            return self.root(Value::Object(class));
        }
        if let Some(value) = self.lookup_type_attr(class, name)? {
            return self.descriptor_get(value, Some(Value::Object(iterator)), class);
        }
        Err(RuntimeError::AttributeMissing {
            object: iterator,
            name: name.into(),
        })
    }
    pub(crate) fn readonly_dictionary_view(
        &self,
        view: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<()> {
        let kind = self.dictionary_view_info(view)?.1.builtin();
        let class = self.builtin_type(kind)?;
        let message = if name == "mapping" {
            format!(
                "attribute 'mapping' of '{}' objects is not writable",
                kind.name()
            )
        } else if self.lookup_type_attr(class, name)?.is_some() {
            format!("'{}' object attribute '{name}' is read-only", kind.name())
        } else {
            format!(
                "'{}' object has no attribute '{name}' and no __dict__ for setting new attributes",
                kind.name()
            )
        };
        let error = self.builtin_exception(
            BuiltinType::AttributeError,
            vec![Value::from(message)],
            None,
        )?;
        if name != "mapping" && self.lookup_type_attr(class, name)?.is_none() {
            self.exception_store_attribute_context(error, "name", Some(Value::from(name)))?;
            self.exception_store_attribute_context(error, "obj", Some(Value::Object(view)))?;
        }
        Err(self.raise(error)?)
    }
    pub(crate) fn initialize_dictionary_view_type(
        &self,
        kind: BuiltinType,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        if !dictionary_auxiliary_kind(kind) {
            return Ok(());
        }
        let is_view = matches!(
            kind,
            BuiltinType::DictKeys | BuiltinType::DictValues | BuiltinType::DictItems
        );
        if is_view {
            let mapping=self.getset_descriptor(class,"mapping",Some("dictionary that this view refers to"),Some(view_mapping),None)?;
            self.set_attr(class,"mapping",Value::Object(mapping))?;
        }
        let methods: &[(&str, NativeCode)] = if is_view {
            &[
                ("__len__", view_len),
                ("__iter__", view_iter),
                ("__reversed__", view_reversed),
                ("__repr__", view_repr),
            ]
        } else {
            &[
                ("__iter__", iterator_self),
                ("__next__", iterator_next_method),
                ("__length_hint__", iterator_hint),
            ]
        };
        for (name, code) in methods {
            let descriptor = if matches!(*name, "__reversed__" | "__length_hint__") {
                self.method_descriptor(class, name, None, *code)?
            } else {
                self.slot_wrapper_descriptor(class, name, None, *code)?
            };
            self.set_attr(class, *name, Value::Object(descriptor))?;
        }
        if matches!(kind, BuiltinType::DictKeys | BuiltinType::DictItems) {
            for (name, code) in [
                ("__contains__", view_contains as NativeCode),
                ("__eq__", view_eq),
                ("__ne__", view_ne),
                ("__lt__", view_lt),
                ("__le__", view_le),
                ("__gt__", view_gt),
                ("__ge__", view_ge),
                ("__or__", view_or),
                ("__ror__", view_ror),
                ("__and__", view_and),
                ("__rand__", view_rand),
                ("__sub__", view_sub),
                ("__rsub__", view_rsub),
                ("__xor__", view_xor),
                ("__rxor__", view_rxor),
            ] {
                let descriptor = self.slot_wrapper_descriptor(class, name, None, code)?;
                self.set_attr(class, name, Value::Object(descriptor))?;
            }
            let descriptor = self.method_descriptor(class, "isdisjoint", None, view_disjoint)?;
            self.set_attr(class, "isdisjoint", Value::Object(descriptor))?;
            self.set_attr(class, "__hash__", Value::None)?;
        }
        Ok(())
    }
    fn dictionary_view_compare(
        &self,
        view: ObjectHandle,
        other: Value,
        op: Comparison,
    ) -> RuntimeResult<Value> {
        if !setlike(self, &other)? {
            return Ok(Value::NotImplemented);
        }
        let left = Value::Object(view);
        let a = self.dictionary_view_len(view)?;
        let b = length(self, &other)?;
        let possible = match op {
            Comparison::Equal | Comparison::NotEqual => a == b,
            Comparison::Less => a < b,
            Comparison::LessEqual => a <= b,
            Comparison::Greater => a > b,
            Comparison::GreaterEqual => a >= b,
            _ => unreachable!(),
        };
        let mut relation = possible;
        if possible {
            let (subset, superset) = if matches!(op, Comparison::Greater | Comparison::GreaterEqual)
            {
                (other, left)
            } else {
                (left, other)
            };
            let iterator = get_iterator(self, subset)?;
            while let Some(value) = iterator_next(self, &iterator.get()?)? {
                if !contains_value(self, &superset, &value.get()?)? {
                    relation = false;
                    break;
                }
            }
        }
        Ok(Value::Bool(if op == Comparison::NotEqual {
            !relation
        } else {
            relation
        }))
    }
    fn dictionary_view_binary(
        &self,
        view: ObjectHandle,
        other: Value,
        operation: &str,
        reflected: bool,
    ) -> RuntimeResult<Value> {
        let _roots = [self.root(Value::Object(view))?, self.root(other.clone())?];
        let this = Value::Object(view);
        if operation == "intersection" {
            let mut container = this;
            let mut iterable = other;
            if matches!(iterable.object(),Some(h) if self.kind(h)==Ok(ObjectKind::Set))
                && self.dictionary_view_len(view)? <= length(self, &iterable)?
            {
                return self.set_operation(iterable.object().unwrap(), operation, &[container]);
            }
            if setlike(self, &iterable)?
                && matches!(iterable.object(),Some(h) if matches!(self.kind(h),Ok(ObjectKind::DictKeys|ObjectKind::DictItems)))
                && length(self, &iterable)? > self.dictionary_view_len(view)?
            {
                std::mem::swap(&mut container, &mut iterable);
            }
            let result = self.set_from_values(vec![])?;
            let _result = self.root(Value::Object(result))?;
            let iterator = get_iterator(self, iterable)?;
            while let Some(value) = iterator_next(self, &iterator.get()?)? {
                let value = value.get()?;
                if contains_value(self, &container, &value)? {
                    self.set_add(result, value)?;
                }
            }
            return Ok(Value::Object(result));
        }
        let (left, right) = if reflected {
            (other, this)
        } else {
            (this, other)
        };
        // CPython's items/items xor cancels equal pairs before hashing values.
        if operation == "symmetric_difference"
            && matches!(left.object(),Some(h) if self.kind(h)==Ok(ObjectKind::DictItems))
            && matches!(right.object(),Some(h) if self.kind(h)==Ok(ObjectKind::DictItems))
        {
            let ld = self.dictionary_view_info(left.object().unwrap())?.0;
            let rd = self.dictionary_view_info(right.object().unwrap())?.0;
            let pending = self.dict()?;
            let _pending = self.root(Value::Object(pending))?;
            for (key, value) in self.dict_items(ld)? {
                self.dict_set(pending, key, value)?;
            }
            let result = self.set_from_values(vec![])?;
            let _result = self.root(Value::Object(result))?;
            // This internal walk mirrors _PyDict_Next, not a public iterator:
            // value comparisons may delete later entries without a size error.
            let mut cursor = 0;
            while let (_, Some((serial, key, value))) =
                self.dictionary_view_cursor(rd, cursor, false)?
            {
                cursor = serial.checked_add(1).ok_or_else(|| {
                    RuntimeError::OverflowError("dictionary cursor overflow".into())
                })?;
                let _fields = [self.root(key.clone())?, self.root(value.clone())?];
                let same = match self.dict_get(pending, &key)? {
                    Some(found) => equal(self, found, value.clone())?,
                    None => false,
                };
                if same {
                    self.dict_remove(pending, &key)?;
                } else {
                    self.set_add(result, Value::Object(self.tuple(vec![key, value])?))?;
                }
            }
            for (key, value) in self.dict_items(pending)? {
                self.set_add(result, Value::Object(self.tuple(vec![key, value])?))?;
            }
            return Ok(Value::Object(result));
        }
        let result = self.set_from_values(vec![])?;
        let _result = self.root(Value::Object(result))?;
        self.set_update(result, left)?;
        if operation == "union" {
            self.set_update(result, right)?;
            return Ok(Value::Object(result));
        }
        if operation == "difference" {
            let iterator = get_iterator(self, right)?;
            while let Some(value) = iterator_next(self, &iterator.get()?)? {
                self.set_discard(result, &value.get()?)?;
            }
            return Ok(Value::Object(result));
        }
        self.set_operation(result, operation, &[right])
    }
}
fn receiver(
    heap: &Heap,
    env: Option<ObjectHandle>,
    call: &BoundCall,
    count: usize,
) -> RuntimeResult<ObjectHandle> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "dictionary view methods take no keyword arguments".into(),
        ));
    }
    if call.varargs.len() != count {
        return Err(RuntimeError::TypeError(format!(
            "expected {count} argument{}, got {}",
            if count == 1 { "" } else { "s" },
            call.varargs.len()
        )));
    }
    heap.native_method_receiver(env)?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("expected dictionary view".into()))
}
macro_rules! unary {
    ($name:ident,$body:expr) => {
        fn $name(
            heap: &mut Heap,
            env: Option<ObjectHandle>,
            call: BoundCall,
        ) -> RuntimeResult<Value> {
            let handle = receiver(heap, env, &call, 0)?;
            ($body)(heap, handle)
        }
    };
}
unary!(view_len, |heap: &Heap, h| Ok(Value::from(
    heap.dictionary_view_len(h)? as i64
)));
unary!(view_iter, |heap: &Heap, h| heap
    .dictionary_view_iterator(h, false)?
    .get());
unary!(view_reversed, |heap: &Heap, h| heap
    .dictionary_view_iterator(h, true)?
    .get());
unary!(view_repr, |heap: &Heap, h| crate::ops::representation(
    heap,
    &Value::Object(h)
)
.map(Value::from));
unary!(iterator_self, |_heap: &Heap, h| Ok(Value::Object(h)));
unary!(iterator_next_method, |heap: &Heap, h| next_value(
    heap,
    &Value::Object(h)
)?
.get());
unary!(iterator_hint, |heap: &Heap, h| {
    let state = heap.iterator_state(h)?;
    let remaining = match (state.source, state.kind) {
        (
            Some(source),
            crate::iterators::IteratorKind::DictView {
                expected_len,
                remaining,
                failed,
                ..
            },
        ) if !failed
            && heap.dictionary_view_metadata(source.object().unwrap())?.0 == expected_len =>
        {
            remaining
        }
        (
            Some(source),
            crate::iterators::IteratorKind::Dict {
                expected_len,
                remaining,
                failed,
            },
        ) if !failed
            && heap.dictionary_view_metadata(source.object().unwrap())?.0 == expected_len =>
        {
            remaining
        }
        _ => 0,
    };
    Ok(Value::from(remaining as i64))
});
fn view_contains(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let h = receiver(heap, env, &call, 1)?;
    Ok(Value::Bool(
        heap.dictionary_view_contains(h, &call.varargs[0])?,
    ))
}
fn view_disjoint(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let h = receiver(heap, env, &call, 1)?;
    let other = call.varargs[0].clone();
    if other == Value::Object(h) {
        return Ok(Value::Bool(heap.dictionary_view_len(h)? == 0));
    }
    let (container, iterable) =
        if setlike(heap, &other)? && heap.dictionary_view_len(h)? < length(heap, &other)? {
            (other, Value::Object(h))
        } else {
            (Value::Object(h), other)
        };
    let iterator = get_iterator(heap, iterable)?;
    while let Some(value) = iterator_next(heap, &iterator.get()?)? {
        if contains_value(heap, &container, &value.get()?)? {
            return Ok(Value::Bool(false));
        }
    }
    Ok(Value::Bool(true))
}
macro_rules! compare {
    ($name:ident,$op:ident) => {
        fn $name(
            heap: &mut Heap,
            env: Option<ObjectHandle>,
            call: BoundCall,
        ) -> RuntimeResult<Value> {
            let h = receiver(heap, env, &call, 1)?;
            heap.dictionary_view_compare(h, call.varargs[0].clone(), Comparison::$op)
        }
    };
}
compare!(view_eq, Equal);
compare!(view_ne, NotEqual);
compare!(view_lt, Less);
compare!(view_le, LessEqual);
compare!(view_gt, Greater);
compare!(view_ge, GreaterEqual);
macro_rules! binary {
    ($name:ident,$op:literal,$reflected:literal) => {
        fn $name(
            heap: &mut Heap,
            env: Option<ObjectHandle>,
            call: BoundCall,
        ) -> RuntimeResult<Value> {
            let h = receiver(heap, env, &call, 1)?;
            heap.dictionary_view_binary(h, call.varargs[0].clone(), $op, $reflected)
        }
    };
}
binary!(view_or, "union", false);
binary!(view_ror, "union", true);
binary!(view_and, "intersection", false);
binary!(view_rand, "intersection", true);
binary!(view_sub, "difference", false);
binary!(view_rsub, "difference", true);
binary!(view_xor, "symmetric_difference", false);
binary!(view_rxor, "symmetric_difference", true);

fn view_mapping(heap:&mut Heap,environment:Option<ObjectHandle>,_call:BoundCall)->RuntimeResult<Value> {
    let receiver=heap.native_method_receiver(environment)?.object().ok_or_else(||RuntimeError::TypeError("expected dictionary view".into()))?;
    let dictionary=heap.dictionary_view_info(receiver)?.0;
    Ok(Value::Object(heap.mapping_proxy(dictionary)?))
}
fn proxy_view_method(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let fields = heap.tuple_items(env.unwrap())?;
    let proxy = fields[0].object().unwrap();
    let Value::Unicode(name) = &fields[1] else {
        unreachable!()
    };
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "mappingproxy.{name}() takes no keyword arguments"
        )));
    }
    if !call.varargs.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "mappingproxy.{name}() takes no arguments ({} given)",
            call.varargs.len()
        )));
    }
    let dictionary = heap.mapping_proxy_dictionary(proxy)?;
    let method = heap.get_attribute(Value::Object(dictionary), name)?;
    heap.call(method.get()?.object().unwrap(), CallArgs::default())?
        .get()
}
pub(crate) fn dictionary_keys(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    dictionary_method(heap, env, call, DictionaryViewKind::Keys)
}
pub(crate) fn dictionary_values(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    dictionary_method(heap, env, call, DictionaryViewKind::Values)
}
pub(crate) fn dictionary_items(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    dictionary_method(heap, env, call, DictionaryViewKind::Items)
}
fn dictionary_method(
    heap: &Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
    kind: DictionaryViewKind,
) -> RuntimeResult<Value> {
    let h = heap
        .native_method_receiver(env)?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("expected dict".into()))?;
    let method = match kind {
        DictionaryViewKind::Keys => "keys",
        DictionaryViewKind::Values => "values",
        DictionaryViewKind::Items => "items",
    };
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "dict.{method}() takes no keyword arguments"
        )));
    }
    if !call.varargs.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "dict.{method}() takes no arguments ({} given)",
            call.varargs.len()
        )));
    }
    Ok(Value::Object(heap.dictionary_view(h, kind)?))
}
