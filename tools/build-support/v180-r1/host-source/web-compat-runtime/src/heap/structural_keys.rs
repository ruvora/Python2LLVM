//! Native structural keys. The original dictionary key owns all tracing
//! edges; canonical components never turn a weak referent into a strong edge.
use super::*;
use num_bigint::BigInt;
use num_traits::{FromPrimitive, ToPrimitive};

const INDEX_MIN_ENTRIES: usize = 16;

/// Buckets for canonical keys whose equality has no user callback. Integral
/// floats, bools and integers use the same key, including signed zero.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) enum PrimitiveKey {
    None,
    NotImplemented,
    Integer(i64),
    BigInteger(BigInt),
    Float(u64),
    Unicode(Rc<str>),
    Bytes(Rc<[u8]>),
    Identity(ObjectHandle),
}

impl CanonicalDictionaryKey {
    fn primitive_key(&self) -> Option<PrimitiveKey> {
        let Self::Value(value) = self else { return None; };
        Some(match value {
            Value::None => PrimitiveKey::None,
            Value::NotImplemented => PrimitiveKey::NotImplemented,
            Value::Bool(value) => PrimitiveKey::Integer(i64::from(*value)),
            Value::Int(value) => value.to_i64().map(PrimitiveKey::Integer)
                .unwrap_or_else(|| PrimitiveKey::BigInteger(value.clone())),
            Value::Float(value) if value.is_finite() && value.fract() == 0.0 => {
                if let Some(number) = value.to_i64() {
                    PrimitiveKey::Integer(number)
                } else {
                    PrimitiveKey::BigInteger(BigInt::from_f64(*value)?)
                }
            }
            Value::Float(value) if value.is_nan() => return None,
            Value::Float(value) => PrimitiveKey::Float(value.to_bits()),
            Value::Unicode(value) => PrimitiveKey::Unicode(value.clone()),
            Value::Bytes(value) => PrimitiveKey::Bytes(value.clone()),
            Value::Object(handle) => PrimitiveKey::Identity(*handle),
        })
    }

    pub(super) fn is_python_hash(&self) -> bool {
        matches!(self, Self::PythonHash { .. })
    }
    fn retained_hash(&self) -> Option<i64> {
        match self {
            Self::Tuple { hash, .. } | Self::PythonHash { hash, .. } => Some(*hash),
            _ => None,
        }
    }
}

fn same_stored_key(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Object(left), Value::Object(right)) => left == right,
        (Value::Unicode(left), Value::Unicode(right)) => Rc::ptr_eq(left, right),
        (Value::Bytes(left), Value::Bytes(right)) => Rc::ptr_eq(left, right),
        (Value::Float(left), Value::Float(right)) => left.to_bits() == right.to_bits(),
        (Value::Int(left), Value::Int(right)) => left == right,
        (Value::Bool(left), Value::Bool(right)) => left == right,
        (Value::None, Value::None) | (Value::NotImplemented, Value::NotImplemented) => true,
        _ => false,
    }
}
impl Dictionary {
    pub(super) fn requires_python_lookup(&self, key: &CanonicalDictionaryKey) -> bool {
        key.is_python_hash()
            || self.python_hash_keys != 0 && matches!(key, CanonicalDictionaryKey::Tuple { .. })
    }

    pub(super) fn insert_key(
        &mut self,
        key: Value,
        canonical: CanonicalDictionaryKey,
        value: Value,
    ) -> RuntimeResult<()> {
        let serial = self.next_serial;
        let next_serial = serial.checked_add(1).ok_or_else(|| {
            RuntimeError::OverflowError("dictionary insertion identity overflow".into())
        })?;
        self.next_serial = next_serial;
        self.python_hash_keys += usize::from(canonical.is_python_hash());
        self.serials.push(serial);
        self.canonical_keys.push(canonical);
        self.entries.push((key, value));
        let position = self.entries.len() - 1;
        if let Some(index) = &mut self.primitive_index {
            if let Some(key) = self.canonical_keys[position].primitive_key() {
                index.insert(key, position);
            }
        } else if self.entries.len() >= INDEX_MIN_ENTRIES
            && self.canonical_keys[position].primitive_key().is_some()
        {
            self.rebuild_primitive_index();
        }
        Ok(())
    }

    pub(super) fn dictionary_key_position(&self, key: &CanonicalDictionaryKey) -> Option<usize> {
        if let Some(index) = &self.primitive_index {
            if let Some(key) = key.primitive_key() {
                return index.get(&key).copied();
            }
        }
        self.canonical_keys.iter().position(|stored| stored == key)
    }

    pub(super) fn rebuild_primitive_index(&mut self) {
        if self.entries.len() < INDEX_MIN_ENTRIES {
            self.primitive_index = None;
            return;
        }
        let index: HashMap<_, _> = self.canonical_keys.iter().enumerate()
            .filter_map(|(position, key)| key.primitive_key().map(|key| (key, position)))
            .collect();
        self.primitive_index = (!index.is_empty()).then(|| Box::new(index));
    }

    pub(super) fn remove_dictionary_entry(&mut self, position: usize) -> (Value, Value) {
        self.serials.remove(position);
        let key = self.canonical_keys.remove(position);
        self.python_hash_keys -= usize::from(key.is_python_hash());
        let pair = self.entries.remove(position);
        if self.entries.len() < INDEX_MIN_ENTRIES / 2 {
            self.primitive_index = None;
        } else if let Some(index) = &mut self.primitive_index {
            if let Some(key) = key.primitive_key() {
                index.remove(&key);
            }
            // The ordered vectors already shift the suffix. Repair only the
            // moved positions so lookups stay O(1) after interior deletions.
            for (offset, key) in self.canonical_keys[position..].iter().enumerate() {
                if let Some(key) = key.primitive_key() {
                    index.insert(key, position + offset);
                }
            }
        }
        pair
    }
}
impl Heap {
    pub(crate) fn uses_object_identity_slots(&self, class: ObjectHandle) -> RuntimeResult<bool> {
        let object = self.builtin_type(BuiltinType::Object)?;
        for name in ["__hash__", "__eq__"] {
            if self.lookup_type_attr(class, name)? != self.get_attr(object, name)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(crate) fn canonical_tuple_key(
        &self,
        tuple: ObjectHandle,
        operation: &str,
        depth: usize,
    ) -> RuntimeResult<CanonicalDictionaryKey> {
        self.tuple_key_semantics(tuple, operation)?;
        // CPython 3.14 tuples retain a successful hash, even if a contained
        // object's hash slot or mutable state later changes. Do not revalidate
        // the contained slots and accidentally reject a cached tuple.
        if let Some(hash) = self.cached_tuple_hash(tuple)? {
            return Ok(CanonicalDictionaryKey::PythonHash {
                identity: tuple,
                hash,
            });
        }
        if depth > 512 {
            return Err(RuntimeError::Unsupported(
                "nested tuple key depth exceeds the native structural-key limit",
            ));
        }
        let error = |name: &str| {
            RuntimeError::TypeError(format!(
                "cannot use 'tuple' as a {operation} (unhashable type: '{name}')"
            ))
        };
        let mut items = Vec::new();
        for value in self.tuple_items(tuple)? {
            if let Some(handle) = value.object() {
                let kind = self.kind(handle)?;
                if kind == ObjectKind::Instance {
                    if let Some(key) = crate::native_complex::canonical_key(self, &value)? {
                        items.push(key);
                        continue;
                    }
                    if let Some(number) = crate::native_float_numeric::canonical_key(self, &value)? {
                        items.push(CanonicalDictionaryKey::Value(number));
                        continue;
                    }
                }
                if matches!(
                    kind,
                    ObjectKind::Tuple | ObjectKind::SysFlags | ObjectKind::TimeStruct
                ) {
                    match self.tuple_key_semantics(handle, operation) {
                        Ok(()) => {}
                        Err(RuntimeError::Unsupported(_) | RuntimeError::TypeError(_)) => {
                            return self.python_tuple_key(tuple, operation);
                        }
                        Err(error) => return Err(error),
                    }
                    let nested = self.canonical_tuple_key(handle, operation, depth + 1)?;
                    if nested.is_python_hash() {
                        return self.python_tuple_key(tuple, operation);
                    }
                    items.push(nested);
                    continue;
                }
                if matches!(
                    kind,
                    ObjectKind::Code | ObjectKind::BoundMethod | ObjectKind::StatResult | ObjectKind::Union
                ) {
                    return self.python_tuple_key(tuple, operation);
                }
                let class = match kind {
                    ObjectKind::Instance | ObjectKind::Exception => {
                        Some(self.instance_class(handle)?)
                    }
                    ObjectKind::Type => self.metaclass(handle)?,
                    _ => None,
                };
                if let Some(class) = class {
                    let hash = self.lookup_type_attr(class, "__hash__")?;
                    if hash == Some(Value::None) {
                        return Err(error(&self.type_metadata(class)?.name));
                    }
                    if !self.uses_object_identity_slots(class)? {
                        return self.python_tuple_key(tuple, operation);
                    }
                }
            }
            let canonical = match self.canonical_dictionary_key(&value) {
                Ok(key) => key,
                Err(RuntimeError::Unsupported(_)) => {
                    return self.python_tuple_key(tuple, operation);
                }
                Err(RuntimeError::Unhashable(kind)) => return Err(error(kind)),
                Err(error) => return Err(error),
            };
            items.push(canonical);
        }
        let hash = self.python_key_hash(tuple, operation, Some("tuple"))?;
        Ok(CanonicalDictionaryKey::Tuple {
            identity: tuple,
            items,
            hash,
        })
    }

    fn python_key_hash(
        &self,
        handle: ObjectHandle,
        operation: &str,
        label: Option<&str>,
    ) -> RuntimeResult<i64> {
        let value = Value::Object(handle);
        let _key = self.root(value.clone())?;
        let message = match crate::native_hash::native_hash_value(&mut self.clone(), value.clone()) {
            Err(RuntimeError::TypeError(message)) => message,
            Err(RuntimeError::Raised(exception))
                if self.exception_info(exception)?.class
                    == Some(self.builtin_type(BuiltinType::TypeError)?) =>
            {
                // CP 3.14 dict_unhashable_type replaces an EXACT TypeError from
                // hashing (including one raised by user code). TypeError
                // subclasses and every equality exception retain identity.
                let _error = self.root(Value::Object(exception))?;
                self.clear_exception(exception)?;
                crate::ops::printable(self, &Value::Object(exception))?
            }
            result => return result,
        };
        let label = match label {
            Some(label) => label.to_owned(),
            None if self.kind(handle)? == ObjectKind::Union => "typing.Union".into(),
            None => self.type_metadata(self.type_of(&value)?)?.name,
        };
        Err(RuntimeError::TypeError(format!(
            "cannot use '{label}' as a {operation} ({message})"
        )))
    }
    fn python_tuple_key(
        &self,
        tuple: ObjectHandle,
        operation: &str,
    ) -> RuntimeResult<CanonicalDictionaryKey> {
        let hash = self.python_key_hash(tuple, operation, Some("tuple"))?;
        Ok(CanonicalDictionaryKey::PythonHash {
            identity: tuple,
            hash,
        })
    }

    pub(crate) fn canonical_python_key(
        &self,
        handle: ObjectHandle,
        operation: &str,
    ) -> RuntimeResult<CanonicalDictionaryKey> {
        Ok(CanonicalDictionaryKey::PythonHash {
            identity: handle,
            hash: self.python_key_hash(handle, operation, None)?,
        })
    }

    /// Allocate roots for operations that can enter Python hashing.
    /// Ordinary int/text dictionary operations retain their old allocation path.
    pub(super) fn root_dictionary_hash_operation(
        &self,
        dictionary: ObjectHandle,
        key: &Value,
        value: Option<&Value>,
    ) -> RuntimeResult<Option<Vec<RootGuard>>> {
        if !key.object().is_some_and(|key| {
            matches!(
                self.kind(key),
                Ok(ObjectKind::Tuple
                    | ObjectKind::StatResult
                    | ObjectKind::SysFlags
                    | ObjectKind::TimeStruct
                    | ObjectKind::Union)
            )
        }) {
            return Ok(None);
        }
        [
            Some(Value::Object(dictionary)),
            Some(key.clone()),
            value.cloned(),
        ]
        .into_iter()
        .flatten()
        .map(|value| self.root(value))
        .collect::<RuntimeResult<Vec<_>>>()
        .map(Some)
    }

    fn find_python_key(
        &self,
        dictionary: ObjectHandle,
        key: &Value,
        canonical: &CanonicalDictionaryKey,
    ) -> RuntimeResult<Option<usize>> {
        self.find_python_key_with_hash(dictionary, key, canonical, |_, key| Ok(key.retained_hash()))
    }

    /// Compare retained keys outside the State borrow. The hash selector may
    /// read cached or canonical hashes and must never invoke a user slot.
    /// Re-find the key and its insertion serial after rich comparison: a
    /// callback can delete or replace it, including by reusing a tail serial.
    pub(super) fn find_python_key_with_hash(
        &self,
        dictionary: ObjectHandle,
        key: &Value,
        canonical: &CanonicalDictionaryKey,
        hash: fn(&Heap, &CanonicalDictionaryKey) -> RuntimeResult<Option<i64>>,
    ) -> RuntimeResult<Option<usize>> {
        let _depth = self.begin_native_key_lookup()?;
        let probe_hash = hash(self, canonical)?;
        let mut index = 0;
        loop {
            let candidate = {
                let state = self
                    .state
                    .try_borrow()
                    .map_err(|_| RuntimeError::BorrowConflict)?;
                let slot = state.validate_handle(dictionary)?;
                let Object::Dict(values) = state.slots[slot].object.as_ref().unwrap() else {
                    return Err(RuntimeError::TypeError("expected dict".into()));
                };
                values.canonical_keys.get(index).map(|stored| {
                    (
                        stored.clone(),
                        values.entries[index].0.clone(),
                        values.serials[index],
                    )
                })
            };
            let Some((stored, stored_value, serial)) = candidate else {
                return Ok(None);
            };
            let (Some(stored_hash), Some(probe_hash)) =
                (hash(self, &stored)?, probe_hash)
            else {
                if stored == *canonical {
                    return Ok(Some(index));
                }
                index += 1;
                continue;
            };
            if stored_hash != probe_hash {
                index += 1;
                continue;
            }
            if key.object().is_some() && stored_value.object() == key.object() {
                return Ok(Some(index));
            }
            // Neither references to the dictionary payload nor an unrooted
            // candidate survive the user __eq__/__bool__ call.
            let _stored = self.root(stored_value.clone())?;
            let equal =
                crate::compare_values(self, stored_value.clone(), key.clone(), crate::Comparison::Equal)?;
            let _equal = self.root(equal.clone())?;
            let equal = crate::truthy(self, &equal)?;
            let current = {
                let state = self
                    .state
                    .try_borrow()
                    .map_err(|_| RuntimeError::BorrowConflict)?;
                let slot = state.validate_handle(dictionary)?;
                let Object::Dict(values) = state.slots[slot].object.as_ref().unwrap() else {
                    unreachable!()
                };
                values.entries.iter().zip(&values.serials).position(
                    |((candidate, _), candidate_serial)| {
                        *candidate_serial == serial
                            && same_stored_key(&stored_value, candidate)
                    },
                )
            };
            if let Some(current) = current {
                if equal {
                    return Ok(Some(current));
                }
                index = current + 1;
            } else {
                index = 0;
            }
        }
    }

    pub(crate) fn dict_set_python_key(
        &self,
        dictionary: ObjectHandle,
        key: Value,
        canonical: CanonicalDictionaryKey,
        value: Value,
    ) -> RuntimeResult<()> {
        let _roots = [
            self.root(Value::Object(dictionary))?,
            self.root(key.clone())?,
            self.root(value.clone())?,
        ];
        let found = self.find_python_key(dictionary, &key, &canonical)?;
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let slot = state.validate_handle(dictionary)?;
        let Object::Dict(values) = state.slots[slot].object.as_mut().unwrap() else {
            unreachable!()
        };
        if let Some(index) = found {
            values.entries[index].1 = value;
        } else {
            values.insert_key(key, canonical, value)?;
        }
        Ok(())
    }
    pub(crate) fn dict_get_python_key(
        &self,
        dictionary: ObjectHandle,
        key: &Value,
        canonical: &CanonicalDictionaryKey,
    ) -> RuntimeResult<Option<Value>> {
        let _roots = [
            self.root(Value::Object(dictionary))?,
            self.root(key.clone())?,
        ];
        let found = self.find_python_key(dictionary, key, canonical)?;
        let value = {
            let state = self
                .state
                .try_borrow()
                .map_err(|_| RuntimeError::BorrowConflict)?;
            let slot = state.validate_handle(dictionary)?;
            let Object::Dict(values) = state.slots[slot].object.as_ref().unwrap() else {
                unreachable!()
            };
            found.map(|index| values.entries[index].1.clone())
        };
        self.pin_values(value.as_slice())?;
        Ok(value)
    }
    pub(crate) fn dict_remove_python_key(
        &self,
        dictionary: ObjectHandle,
        key: &Value,
        canonical: &CanonicalDictionaryKey,
    ) -> RuntimeResult<Option<Value>> {
        let _roots = [
            self.root(Value::Object(dictionary))?,
            self.root(key.clone())?,
        ];
        let found = self.find_python_key(dictionary, key, canonical)?;
        let value = {
            let mut state = self
                .state
                .try_borrow_mut()
                .map_err(|_| RuntimeError::BorrowConflict)?;
            let slot = state.validate_handle(dictionary)?;
            let Object::Dict(values) = state.slots[slot].object.as_mut().unwrap() else {
                unreachable!()
            };
            found.map(|index| values.remove_dictionary_entry(index).1)
        };
        self.pin_values(value.as_slice())?;
        Ok(value)
    }
}
