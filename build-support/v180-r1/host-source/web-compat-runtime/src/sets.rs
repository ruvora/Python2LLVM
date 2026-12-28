//! Actual native mutable/immutable set values over private traced dictionaries.
use crate::{
    Argument, BoundCall, BuiltinType, CallArgs, Comparison, Heap,
    ObjectHandle, ObjectKind, RootGuard, RuntimeError, RuntimeResult, Value,
    get_iterator, iterator_next,
};
use crate::heap::CanonicalDictionaryKey;
mod subclasses;

impl Heap {
    pub(crate) fn set_operand(&self, value: &Value) -> RuntimeResult<Option<ObjectHandle>> {
        match value.object() {
            Some(handle) if matches!(self.kind(handle)?, ObjectKind::Set | ObjectKind::FrozenSet) => Ok(Some(handle)),
            _ => Ok(None),
        }
    }

    pub(crate) fn exact_set_operand(&self, value: &Value) -> RuntimeResult<bool> {
        let Some(handle) = self.set_operand(value)? else {
            return Ok(false);
        };
        Ok(self.set_native_class(handle)?.is_none())
    }

    pub(crate) fn compare_set_members(
        &self, handle: ObjectHandle, other: &Value, comparison: Comparison,
    ) -> RuntimeResult<Value> {
        let Some(other) = self.set_operand(other)? else {
            return Ok(Value::NotImplemented);
        };
        let left = self.set_len(handle)?;
        let right = self.set_len(other)?;
        let possible = match comparison {
            Comparison::Equal | Comparison::NotEqual => left == right,
            Comparison::Less => left < right,
            Comparison::LessEqual => left <= right,
            Comparison::Greater => left > right,
            Comparison::GreaterEqual => left >= right,
            _ => return Ok(Value::NotImplemented),
        };
        if handle == other {
            return Ok(Value::Bool(possible != (comparison == Comparison::NotEqual)));
        }
        let (small, large) = if matches!(comparison, Comparison::Greater | Comparison::GreaterEqual) {
            (other, handle)
        } else {
            (handle, other)
        };
        let mut relation = possible;
        if possible {
            let _sets = [self.root(Value::Object(small))?, self.root(Value::Object(large))?];
            let (values, _values) = self.rooted_set_entries(small)?;
            let dictionary = self.set_dictionary(large)?;
            for (value, key) in values {
                if self.set_prepared_index(large, dictionary, &value, &key)?.is_none() {
                    relation = false;
                    break;
                }
            }
        }
        Ok(Value::Bool(relation != (comparison == Comparison::NotEqual)))
    }

    fn set_source_iterator(&self, source: Value) -> RuntimeResult<RootGuard> {
        if let Some(handle) = self.set_operand(&source)? {
            return crate::iterators::native_set_iterator(self, handle);
        }
        get_iterator(self, source)
    }

    pub(crate) fn consume_set_source(&self, handle: ObjectHandle, source: Value) -> RuntimeResult<()> {
        let _target = self.root(Value::Object(handle))?;
        if let Some(source) = self.set_operand(&source)? {
            if handle == source {
                return Ok(());
            }
            let dictionary = self.set_dictionary(handle)?;
            if self.set_copy_entries_if_empty(self.set_dictionary(source)?, dictionary)? {
                return Ok(());
            }
            let (values, _values) = self.rooted_set_entries(source)?;
            for (value, key) in values {
                self.set_store_prepared(handle, dictionary, value, key)?;
            }
            return Ok(());
        }
        let iterator = self.set_source_iterator(source)?;
        while let Some(value) = iterator_next(self, &iterator.get()?)? {
            self.set_insert_initial(handle, value.get()?)?;
        }
        Ok(())
    }
    pub fn set_is_frozen(&self, handle: ObjectHandle) -> RuntimeResult<bool> {
        match self.kind(handle)? {
            ObjectKind::Set => Ok(false),
            ObjectKind::FrozenSet => Ok(true),
            _ => Err(RuntimeError::TypeError("expected set or frozenset".into())),
        }
    }
    fn set_element_key(&self, owner: ObjectHandle, value: &Value) -> RuntimeResult<CanonicalDictionaryKey> {
        self.validate(value)?;
        if let Value::Float(value) = value {
            if value.is_nan() {
                return Err(RuntimeError::Unsupported(
                    "NaN set element identity requires boxed float objects",
                ));
            }
        }
        let Some(handle) = value.object() else {
            return Ok(CanonicalDictionaryKey::Value(value.clone()));
        };
        let kind = self.kind(handle)?;
        if kind == ObjectKind::Instance {
            if let Some(key) = crate::native_complex::canonical_key(self, value)? {
                return Ok(key);
            }
            if let Some(key) = crate::native_float_numeric::canonical_key(self, value)? {
                return Ok(CanonicalDictionaryKey::Value(key));
            }
        }
        if kind==ObjectKind::Range{return Err(RuntimeError::Unsupported("range structural hashing is not implemented"));}
        if matches!(kind, ObjectKind::Tuple | ObjectKind::StatResult | ObjectKind::SysFlags | ObjectKind::TimeStruct) {
            let _owner = self.root(Value::Object(owner))?;
            return self.canonical_tuple_key(handle, "set element", 0);
        }
        if kind == ObjectKind::FrozenSet {
            return self.frozen_dictionary_key(handle);
        }
        if kind == ObjectKind::Union {
            let _owner = self.root(Value::Object(owner))?;
            return self.canonical_python_key(handle, "set element");
        }
        let unhashable = match kind {
            ObjectKind::WeakProxy => Some(if self.weak_proxy_info(value.object().unwrap())?.callable {"weakref.CallableProxyType"}else{"weakref.ProxyType"}),
            ObjectKind::Context => Some("_contextvars.Context"),
            ObjectKind::ContextToken => Some("_contextvars.Token"),
            ObjectKind::List => Some("list"),
            ObjectKind::Dict | ObjectKind::MappingProxy => Some("dict"),
            ObjectKind::DictKeys=>Some("dict_keys"),
            ObjectKind::DictItems=>Some("dict_items"),
            ObjectKind::Set => Some("set"),
            ObjectKind::Cell => Some("cell"),
            _ => None,
        };
        if let Some(name) = unhashable {
            return Err(RuntimeError::TypeError(format!(
                "cannot use '{name}' as a set element (unhashable type: '{name}')"
            )));
        }
        if matches!(
            kind,
            ObjectKind::Code | ObjectKind::BoundMethod
        ) {
            return Err(RuntimeError::Unsupported(
                "recursive/structural set element hashing is not implemented",
            ));
        }
        let class = match kind {
            ObjectKind::Instance | ObjectKind::Exception => Some(self.instance_class(handle)?),
            ObjectKind::Type => self.metaclass(handle)?,
            _ => None,
        };
        if let Some(class) = class {
            let hash = self.lookup_type_attr(class, "__hash__")?;
            if hash == Some(Value::None) {
                let name = self.type_metadata(class)?.name;
                return Err(RuntimeError::TypeError(format!(
                    "cannot use '{name}' as a set element (unhashable type: '{name}')"
                )));
            }
            if !self.uses_object_identity_slots(class)? {
                let _owner = self.root(Value::Object(owner))?;
                return self.canonical_python_key(handle, "set element");
            }
        }
        self.canonical_dictionary_key(value)
    }
    fn mutable_set(&self, handle: ObjectHandle) -> RuntimeResult<ObjectHandle> {
        if self.set_is_frozen(handle)? {
            return Err(RuntimeError::TypeError("frozenset is immutable".into()));
        }
        self.set_dictionary(handle)
    }
    fn set_insert_initial(&self, handle: ObjectHandle, value: Value) -> RuntimeResult<()> {
        let dictionary = self.set_dictionary(handle)?;
        let key = self.set_element_key(handle, &value)?;
        self.set_store_prepared(handle, dictionary, value, key)
    }
    pub fn set_from_values(&self, values: Vec<Value>) -> RuntimeResult<ObjectHandle> {
        self.set_from_values_kind(values, false)
    }
    pub fn frozenset_from_values(&self, values: Vec<Value>) -> RuntimeResult<ObjectHandle> {
        self.set_from_values_kind(values, true)
    }
    fn set_from_values_kind(
        &self,
        values: Vec<Value>,
        frozen: bool,
    ) -> RuntimeResult<ObjectHandle> {
        let _values = values
            .iter()
            .map(|value| self.root(value.clone()))
            .collect::<RuntimeResult<Vec<_>>>()?;
        let handle = self.allocate_set(frozen)?;
        let _root = self.root(Value::Object(handle))?;
        for value in values {
            self.set_insert_initial(handle, value)?;
        }
        Ok(handle)
    }
    pub fn set_items(&self, handle: ObjectHandle) -> RuntimeResult<Vec<Value>> {
        Ok(self
            .dict_items(self.set_dictionary(handle)?)?
            .into_iter()
            .map(|(key, _)| key)
            .collect())
    }
    pub fn set_len(&self, handle: ObjectHandle) -> RuntimeResult<usize> {
        self.dict_len(self.set_dictionary(handle)?)
    }
    pub fn set_contains(&self, handle: ObjectHandle, value: &Value) -> RuntimeResult<bool> {
        let dictionary = self.set_dictionary(handle)?;
        self.set_lookup_key(value)?;
        let key = self.set_element_key(handle, value)?;
        Ok(self.set_prepared_index(handle, dictionary, value, &key)?.is_some())
    }
    pub fn set_add(&self, handle: ObjectHandle, value: Value) -> RuntimeResult<()> {
        let dictionary = self.mutable_set(handle)?;
        let key = self.set_element_key(handle, &value)?;
        self.set_store_prepared(handle, dictionary, value, key)
    }
    pub fn set_discard(&self, handle: ObjectHandle, value: &Value) -> RuntimeResult<()> {
        let dictionary = self.mutable_set(handle)?;
        self.set_lookup_key(value)?;
        let key = self.set_element_key(handle, value)?;
        self.set_remove_prepared(handle, dictionary, value, &key)?;
        Ok(())
    }
    pub fn set_remove(&self, handle: ObjectHandle, value: &Value) -> RuntimeResult<()> {
        let dictionary = self.mutable_set(handle)?;
        self.set_lookup_key(value)?;
        let key = self.set_element_key(handle, value)?;
        if !self.set_remove_prepared(handle, dictionary, value, &key)? {
            let error = self.builtin_exception(BuiltinType::KeyError, vec![value.clone()], None)?;
            return Err(self.raise(error)?);
        }
        Ok(())
    }
    pub fn set_clear(&self, handle: ObjectHandle) -> RuntimeResult<()> {
        self.set_clear_entries(self.mutable_set(handle)?)
    }
    pub fn set_pop(&self, handle: ObjectHandle) -> RuntimeResult<Value> {
        let dictionary = self.mutable_set(handle)?;
        let Some(key) = self.set_remove_entry(dictionary, 0)? else {
            let error = self.builtin_exception(
                BuiltinType::KeyError,
                vec![Value::from("pop from an empty set")],
                None,
            )?;
            return Err(self.raise(error)?);
        };
        Ok(key)
    }
    pub fn set_update(&self, handle: ObjectHandle, iterable: Value) -> RuntimeResult<()> {
        self.mutable_set(handle)?;
        self.consume_set_source(handle, iterable)
    }
    pub(crate) fn construct_set(
        &self,
        frozen: bool,
        arguments: &CallArgs,
    ) -> RuntimeResult<RootGuard> {
        let name = if frozen { "frozenset" } else { "set" };
        if arguments
            .arguments
            .iter()
            .any(|arg| matches!(arg, Argument::Keyword(..)))
        {
            return Err(RuntimeError::TypeError(format!(
                "{name}() takes no keyword arguments"
            )));
        }
        if arguments.arguments.len() > 1 {
            return Err(RuntimeError::TypeError(format!(
                "{name} expected at most 1 argument, got {}",
                arguments.arguments.len()
            )));
        }
        let value = arguments.arguments.first().map(|arg| match arg {
            Argument::Positional(value) => value.clone(),
            _ => unreachable!(),
        });
        if let Some(value) = &value
            && let Some(source) = self.set_operand(value)?
        {
            if frozen && self.set_is_frozen(source)? && self.set_native_class(source)?.is_none() {
                return self.root(value.clone());
            }
            return self.root(Value::Object(self.set_copy_as(source, frozen)?));
        }
        let handle = self.allocate_set(frozen)?;
        let root = self.root(Value::Object(handle))?;
        if let Some(value) = value {
            self.consume_set_source(handle, value)?;
        }
        Ok(root)
    }
    pub(crate) fn set_attribute_value(
        &mut self,
        handle: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let instance = Value::Object(handle);
        let class = self.type_of(&instance)?;
        if self.set_native_class(handle)?.is_some() {
            return self.set_subtype_attribute(handle, class, name);
        }
        if name == "__class__" {
            return self.root(Value::Object(class));
        }
        if let Some(descriptor) = self.lookup_type_attr(class, name)? {
            return self.descriptor_get(descriptor, Some(instance), class);
        }
        Err(self.set_attribute_error(handle, name, false)?)
    }
    pub(crate) fn mutate_set_attribute(
        &self,
        handle: ObjectHandle,
        name: &str,
        value: Value,
    ) -> RuntimeResult<()> {
        self.validate(&value)?;
        if let Some(class) = self.set_native_class(handle)? {
            return self.mutate_set_subtype_attribute(handle, class, name, Some(value));
        }
        if name == "__class__" {
            if !matches!(value,Value::Object(class)if self.kind(class)?==ObjectKind::Type) {
                return Err(RuntimeError::TypeError(format!(
                    "__class__ must be set to a class, not '{}' object",
                    self.type_metadata(self.type_of(&value)?)?.name
                )));
            }
            return Err(RuntimeError::TypeError(
                "__class__ assignment only supported for mutable types or ModuleType subclasses"
                    .into(),
            ));
        }
        let class = self.type_of(&Value::Object(handle))?;
        if self.lookup_type_attr(class, name)?.is_some() {
            let kind = if self.set_is_frozen(handle)? {
                "frozenset"
            } else {
                "set"
            };
            let exception = self.builtin_exception(
                BuiltinType::AttributeError,
                vec![Value::from(format!(
                    "'{kind}' object attribute '{name}' is read-only"
                ))],
                None,
            )?;
            return Err(self.raise(exception)?);
        }
        Err(self.set_attribute_error(handle, name, true)?)
    }
    fn set_attribute_error(
        &self,
        handle: ObjectHandle,
        name: &str,
        setting: bool,
    ) -> RuntimeResult<RuntimeError> {
        let kind = if self.set_is_frozen(handle)? {
            "frozenset"
        } else {
            "set"
        };
        let exception = self.builtin_exception(
            BuiltinType::AttributeError,
            vec![Value::from(format!(
                "'{kind}' object has no attribute '{name}'{}",
                if setting {
                    " and no __dict__ for setting new attributes"
                } else {
                    ""
                }
            ))],
            None,
        )?;
        self.raise(exception)
    }
    fn set_copy_as(&self, handle: ObjectHandle, frozen: bool) -> RuntimeResult<ObjectHandle> {
        let _source = self.root(Value::Object(handle))?;
        let copy = self.allocate_set(frozen)?;
        let _copy = self.root(Value::Object(copy))?;
        self.set_copy_entries_if_empty(self.set_dictionary(handle)?, self.set_dictionary(copy)?)?;
        Ok(copy)
    }

    fn set_copy(&self, handle: ObjectHandle) -> RuntimeResult<ObjectHandle> {
        let frozen = self.set_is_frozen(handle)?;
        if frozen && self.set_native_class(handle)?.is_none() {
            return Ok(handle);
        }
        self.set_copy_as(handle, frozen)
    }

    fn rooted_set_entries(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<(Vec<(Value, CanonicalDictionaryKey)>, Vec<RootGuard>)> {
        let entries = self.set_retained_entries(self.set_dictionary(handle)?)?;
        let roots = entries.iter().map(|(value, _)| self.root(value.clone()))
            .collect::<RuntimeResult<Vec<_>>>()?;
        Ok((entries, roots))
    }
    pub(crate) fn set_operation(
        &self,
        handle: ObjectHandle,
        name: &str,
        others: &[Value],
    ) -> RuntimeResult<Value> {
        let frozen = self.set_is_frozen(handle)?;
        self.set_operation_in_family(handle, name, others, frozen)
    }
    fn set_operation_in_family(
        &self,
        handle: ObjectHandle,
        name: &str,
        others: &[Value],
        frozen: bool,
    ) -> RuntimeResult<Value> {
        let mut result_root = self.root(Value::Object(self.set_copy_as(handle, false)?))?;
        for other in others {
            let result = result_root.get()?.object().expect("native set result");
            if name == "intersection" {
                result_root = self.set_intersection_one(result, other.clone())?;
                continue;
            }
            if name == "union" {
                self.consume_set_source(result, other.clone())?;
                continue;
            }
            let other_set = self.construct_set(
                false,
                &CallArgs {
                    arguments: vec![Argument::Positional(other.clone())],
                },
            )?;
            let other = other_set.get()?.object().expect("native set source");
            let (members, _members) = self.rooted_set_entries(other)?;
            let dictionary = self.set_dictionary(result)?;
            match name {
                "difference" => {
                    for (value, key) in members {
                        self.set_remove_prepared(result, dictionary, &value, &key)?;
                    }
                }
                "symmetric_difference" => {
                    for (value, key) in members {
                        if let Some(index) = self.set_prepared_index(result, dictionary, &value, &key)? {
                            self.set_remove_entry(dictionary, index)?;
                        } else {
                            self.set_append_prepared(dictionary, value, key)?;
                        }
                    }
                }
                _ => unreachable!(),
            }
        }
        let result = result_root.get()?.object().expect("native set result");
        if frozen {
            Ok(Value::Object(self.set_copy_as(result, true)?))
        } else {
            Ok(Value::Object(result))
        }
    }

    fn set_intersection_one(&self, handle: ObjectHandle, other: Value) -> RuntimeResult<RootGuard> {
        let result = self.allocate_set(false)?;
        let root = self.root(Value::Object(result))?;
        let result_dictionary = self.set_dictionary(result)?;
        if let Some(other_set) = self.set_operand(&other)? {
            let (source, target) = if self.set_len(other_set)? > self.set_len(handle)? {
                (handle, other_set)
            } else {
                (other_set, handle)
            };
            let _target = self.root(Value::Object(target))?;
            let dictionary = self.set_dictionary(target)?;
            let (entries, _entries) = self.rooted_set_entries(source)?;
            for (value, key) in entries {
                if self.set_prepared_index(target, dictionary, &value, &key)?.is_some() {
                    self.set_store_prepared(result, result_dictionary, value, key)?;
                }
            }
            return Ok(root);
        }
        let expected = self.set_len(handle)?;
        let dictionary = self.set_dictionary(handle)?;
        let iterator = self.set_source_iterator(other)?;
        while let Some(value) = iterator_next(self, &iterator.get()?)? {
            let value = value.get()?;
            let key = self.set_element_key(handle, &value)?;
            if self.set_prepared_index(handle, dictionary, &value, &key)?.is_some() {
                self.set_store_prepared(result, result_dictionary, value, key)?;
                if self.set_len(result)? == expected {
                    break;
                }
            }
        }
        Ok(root)
    }

    fn set_inplace_members(&self, handle: ObjectHandle, name: &str, other: Value) -> RuntimeResult<Value> {
        let result = self.set_operation(handle, name, &[other])?;
        let _result = self.root(result.clone())?;
        let result = result.object().expect("native set operation result");
        self.set_clear(handle)?;
        self.set_update(handle, Value::Object(result))?;
        Ok(Value::Object(handle))
    }
    fn set_lookup_key(&self, value: &Value) -> RuntimeResult<()> {
        if matches!(value,Value::Object(handle)if self.kind(*handle)?==ObjectKind::Set) {
            return Err(RuntimeError::Unsupported(
                "mutable set lookup through a temporary frozenset is not implemented",
            ));
        }
        Ok(())
    }
}
fn run_set_method(
    heap: &mut Heap,
    handle: ObjectHandle,
    name: &str,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    let kind = if heap.set_is_frozen(handle)? {
        "frozenset"
    } else {
        "set"
    };
    if !arguments.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "{kind}.{name}() takes no keyword arguments"
        )));
    }
    let count = arguments.varargs.len();
    let expected = match name {
        "copy" | "pop" | "clear" | "__iter__" | "__len__" => Some(0),
        "add"
        | "discard"
        | "remove"
        | "__contains__"
        | "isdisjoint"
        | "issubset"
        | "issuperset"
        | "symmetric_difference"
        | "symmetric_difference_update" => Some(1),
        _ => None,
    };
    if let Some(expected) = expected {
        if count != expected {
            return Err(RuntimeError::TypeError(if expected == 0 {
                format!("{kind}.{name}() takes no arguments ({count} given)")
            } else {
                format!("{kind}.{name}() takes exactly one argument ({count} given)")
            }));
        }
    }
    match name {
        "__iter__" => crate::iterators::native_set_iterator(heap, handle)?.get(),
        "__len__" => Ok(Value::Int(heap.set_len(handle)?.into())),
        "__contains__" => Ok(Value::Bool(
            heap.set_contains(handle, &arguments.varargs[0])?,
        )),
        "add" => {
            heap.set_add(handle, arguments.varargs[0].clone())?;
            Ok(Value::None)
        }
        "discard" => {
            heap.set_discard(handle, &arguments.varargs[0])?;
            Ok(Value::None)
        }
        "remove" => {
            heap.set_remove(handle, &arguments.varargs[0])?;
            Ok(Value::None)
        }
        "pop" => heap.set_pop(handle),
        "clear" => {
            heap.set_clear(handle)?;
            Ok(Value::None)
        }
        "copy" => Ok(Value::Object(heap.set_copy(handle)?)),
        "update" => {
            for other in arguments.varargs {
                heap.set_update(handle, other)?;
            }
            Ok(Value::None)
        }
        "isdisjoint" => {
            if let Some(other) = heap.set_operand(&arguments.varargs[0])? {
                let dictionary = heap.set_dictionary(handle)?;
                let (members, _members) = heap.rooted_set_entries(other)?;
                for (value, key) in members {
                    if heap.set_prepared_index(handle, dictionary, &value, &key)?.is_some() {
                        return Ok(Value::Bool(false));
                    }
                }
                return Ok(Value::Bool(true));
            }
            let iterator = heap.set_source_iterator(arguments.varargs[0].clone())?;
            while let Some(value) = iterator_next(heap, &iterator.get()?)? {
                if heap.set_contains(handle, &value.get()?)? {
                    return Ok(Value::Bool(false));
                }
            }
            Ok(Value::Bool(true))
        }
        "issuperset" => {
            if heap.set_operand(&arguments.varargs[0])?.is_some() {
                return heap.compare_set_members(handle, &arguments.varargs[0], Comparison::GreaterEqual);
            }
            let iterator = heap.set_source_iterator(arguments.varargs[0].clone())?;
            while let Some(value) = iterator_next(heap, &iterator.get()?)? {
                if !heap.set_contains(handle, &value.get()?)? {
                    return Ok(Value::Bool(false));
                }
            }
            Ok(Value::Bool(true))
        }
        "issubset" => {
            let other = heap.construct_set(
                false,
                &CallArgs {
                    arguments: vec![Argument::Positional(arguments.varargs[0].clone())],
                },
            )?;
            heap.compare_set_members(handle, &other.get()?, Comparison::LessEqual)
        }
        "difference_update" => {
            for other in arguments.varargs {
                if other == Value::Object(handle) {
                    heap.set_clear(handle)?;
                    continue;
                }
                if let Some(other) = heap.set_operand(&other)? {
                    let dictionary = heap.mutable_set(handle)?;
                    let (members, _members) = heap.rooted_set_entries(other)?;
                    for (value, key) in members {
                        heap.set_remove_prepared(handle, dictionary, &value, &key)?;
                    }
                    continue;
                }
                let iterator = heap.set_source_iterator(other)?;
                while let Some(value) = iterator_next(heap, &iterator.get()?)? {
                    heap.set_discard(handle, &value.get()?)?;
                }
            }
            Ok(Value::None)
        }
        "intersection_update" | "symmetric_difference_update" => {
            let operation = name.strip_suffix("_update").unwrap();
            let value = heap.set_operation(handle, operation, &arguments.varargs)?;
            let _value = heap.root(value.clone())?;
            let result = value.object().unwrap();
            heap.set_clear(handle)?;
            heap.set_update(handle, Value::Object(result))?;
            Ok(Value::None)
        }
        _ => heap.set_operation(handle, name, &arguments.varargs),
    }
}
