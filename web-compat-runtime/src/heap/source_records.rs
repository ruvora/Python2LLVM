//! Guarded snapshot and write-back for closed native record regions.
use super::*;
use num_traits::ToPrimitive;

#[doc(hidden)]
pub struct RecordBinding {
    object: ObjectHandle,
    class: ObjectHandle,
    fields: &'static [&'static str],
    positions: [usize; 16],
    values: [i64; 16],
}

impl RecordBinding {
    pub fn value(&self, field: u32) -> i64 {
        self.values[field as usize]
    }
}

impl Heap {
    pub fn source_bind_record_slot(
        &self,
        locals: ObjectHandle,
        slot: u32,
        fields: &'static [&'static str],
    ) -> Option<RecordBinding> {
        let state = self.state.try_borrow().ok()?;
        if state.frames.last()?.materialized.is_some() {
            return None;
        }
        let (bindings, _) = state.local_bindings(locals).ok()?;
        let value = state.local_value_ref(&bindings.get(slot as usize)?.1).ok()??;
        self.source_bind_record(value, fields)
    }

    /// The first record layout accepts ordinary inline instance attributes. Guard
    /// the live class and its namespace, since Python annotations are only hints.
    pub fn source_bind_record(
        &self,
        receiver: &Value,
        fields: &'static [&'static str],
    ) -> Option<RecordBinding> {
        if fields.len() > 16 {
            return None;
        }
        let object = receiver.object()?;
        let state = self.state.try_borrow().ok()?;
        let index = state.validate_handle(object).ok()?;
        let Object::Instance {
            class,
            attributes,
            dictionary: None,
            native_payload: None,
            ..
        } = state.slots[index].object.as_ref()?
        else {
            return None;
        };
        let class_index = state.validate_handle(*class).ok()?;
        let Object::Type {
            mro,
            slot_layout,
            attributes: class_attributes,
            dictionary,
            ..
        } = state.slots[class_index].object.as_ref()?
        else {
            return None;
        };
        let base = *state.builtin_types.get(&BuiltinType::Object)?;
        if mro.as_slice() != [base] || !slot_layout.dictionary {
            return None;
        }
        let namespace = if let Some(dictionary) = dictionary {
            let index = state.validate_handle(*dictionary).ok()?;
            let Object::Dict(namespace) = state.slots[index].object.as_ref()? else {
                return None;
            };
            if namespace.native_class.is_some() {
                return None;
            }
            Some(namespace)
        } else {
            None
        };
        let has_member = |name: &str| {
            if let Some(namespace) = namespace {
                let key = CanonicalDictionaryKey::Value(Value::from(name));
                namespace.requires_python_lookup(&key)
                    || namespace.dictionary_key_position(&key).is_some()
            } else {
                class_attributes.iter().any(|(key, _)| key == name)
            }
        };
        if has_member("__getattribute__") || has_member("__setattr__") || has_member("__getattr__")
        {
            return None;
        }
        let mut positions = [0; 16];
        let mut values = [0; 16];
        for (slot, name) in fields.iter().enumerate() {
            if name.starts_with("__") || has_member(name) {
                return None;
            }
            let position = attributes.iter().position(|(key, _)| key == name)?;
            let Value::Int(number) = &attributes[position].1 else {
                return None;
            };
            positions[slot] = position;
            values[slot] = number.to_i64()?;
        }
        state
            .record_request_profile(|profile| profile.native_unboxed_values += fields.len() as u64);
        Some(RecordBinding {
            object,
            class: *class,
            fields,
            positions,
            values,
        })
    }

    /// All native work before commit is unobservable. Validate every location
    /// before replacing any value so a miss can still execute the Python body.
    pub fn source_commit_record(
        &self,
        binding: RecordBinding,
        values: &[i64],
        writes: &[bool],
    ) -> bool {
        let count = binding.fields.len();
        if values.len() != count || writes.len() != count {
            return false;
        }
        let Ok(mut state) = self.state.try_borrow_mut() else {
            return false;
        };
        let Ok(index) = state.validate_handle(binding.object) else {
            return false;
        };
        let Some(Object::Instance {
            class,
            attributes,
            dictionary: None,
            ..
        }) = state.slots[index].object.as_mut()
        else {
            return false;
        };
        if *class != binding.class {
            return false;
        }
        for (slot, position) in binding.positions[..count].iter().enumerate() {
            let Some((key, Value::Int(number))) = attributes.get(*position) else {
                return false;
            };
            if key != binding.fields[slot] || number.to_i64() != Some(binding.values[slot]) {
                return false;
            }
        }
        let mut written = 0;
        for (slot, position) in binding.positions[..count].iter().enumerate() {
            if writes[slot] {
                attributes[*position].1 = Value::from(values[slot]);
                written += 1;
            }
        }
        state.record_request_profile(|profile| {
            profile.native_boxed_values += written;
            profile.native_record_writes += written;
        });
        true
    }

    pub fn source_exact_i64_argument(
        &self,
        arguments: &crate::BoundCall,
        name: &str,
    ) -> Option<i64> {
        let Value::Int(value) = arguments.get(name)? else {
            return None;
        };
        let value = value.to_i64()?;
        self.record_request_profile(|profile| profile.native_unboxed_values += 1);
        Some(value)
    }

    pub fn source_native_boundary(&self, completed: bool, boxed: u32) {
        self.record_request_profile(|profile| {
            profile.native_boundary_attempts += 1;
            profile.native_boundary_completed += u64::from(completed);
            profile.native_boxed_values += u64::from(boxed);
        });
    }
}
