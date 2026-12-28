//! Build a literal projection without running Python while values are borrowed.
use super::*;

#[doc(hidden)]
pub enum ProjectionRead {
    Local(u32, &'static [&'static str]),
    Text(&'static str),
    Bool(bool),
    None,
}

impl State {
    fn projection_object(&self, handle: ObjectHandle) -> Option<&Object> {
        self.slots[self.validate_handle(handle).ok()?]
            .object
            .as_ref()
    }

    fn projection_namespace<'a>(
        &'a self,
        dictionary: Option<ObjectHandle>,
        attributes: &'a [(String, Value)],
        name: &str,
    ) -> Option<Option<&'a Value>> {
        if let Some(dictionary) = dictionary {
            let Object::Dict(dictionary) = self.projection_object(dictionary)? else {
                return None;
            };
            if dictionary.native_class.is_some() || dictionary.python_hash_keys != 0 {
                return None;
            }
            let key = CanonicalDictionaryKey::Value(Value::from(name));
            return Some(
                dictionary
                    .dictionary_key_position(&key)
                    .map(|i| &dictionary.entries[i].1),
            );
        }
        Some(
            attributes
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value),
        )
    }

    fn projection_field<'a>(&'a self, value: &Value, name: &str) -> Option<&'a Value> {
        if name.starts_with("__") {
            return None;
        }
        let Object::Instance {
            class,
            dictionary,
            attributes,
            native_payload: None,
            ..
        } = self.projection_object(value.object()?)?
        else {
            return None;
        };
        let stored = self.projection_namespace(*dictionary, attributes, name)??;
        let Object::Type { mro, .. } = self.projection_object(*class)? else {
            return None;
        };
        let object = *self.builtin_types.get(&BuiltinType::Object)?;
        if mro.last() != Some(&object) {
            return None;
        }
        for owner in std::iter::once(class).chain(mro.iter()) {
            let Object::Type {
                dictionary,
                attributes,
                ..
            } = self.projection_object(*owner)?
            else {
                return None;
            };
            if self
                .projection_namespace(*dictionary, attributes, name)?
                .is_some()
                || (*owner != object
                    && self
                        .projection_namespace(*dictionary, attributes, "__getattribute__")?
                        .is_some())
            {
                return None;
            }
        }
        // __getattr__ only runs on a miss. Held storage has already proved a hit.
        Some(stored)
    }
}

impl Heap {
    pub fn source_canonical_range(&self, globals: ObjectHandle) -> bool {
        let probe = || {
            let state = self.state.try_borrow().ok()?;
            let expected = state.source_intrinsics[crate::SourceIntrinsic::Range as usize]?;
            let Object::Module { dictionary: Some(dictionary), .. } =
                state.projection_object(globals)? else { return None };
            if let Some(value) = state.projection_namespace(Some(*dictionary), &[], "range")? {
                return Some(value.object() == Some(expected));
            }
            let builtins = state.frames.last()?.builtins.as_ref()?.object()?;
            let dictionary = match state.projection_object(builtins)? {
                Object::Dict(_) => builtins,
                Object::Module { dictionary: Some(dictionary), .. } => *dictionary,
                _ => return None,
            };
            Some(state.projection_namespace(Some(dictionary), &[], "range")??.object() == Some(expected))
        };
        probe().unwrap_or(false)
    }

    /// A miss leaves Python evaluation untouched. Allocation happens after the
    /// complete guard and keeps original identities for reference-valued fields.
    pub fn source_project_record(
        &self,
        locals: ObjectHandle,
        fields: &'static [(&'static str, ProjectionRead)],
    ) -> Option<RuntimeResult<Value>> {
        self.record_request_profile(|row| row.native_boundary_attempts += 1);
        let state = self.state.try_borrow().ok()?;
        let (bindings, _) = state.local_bindings(locals).ok()?;
        let mut output = Dictionary::default();
        let mut borrowed = 0;
        for (name, read) in fields {
            let value = match read {
                ProjectionRead::Local(slot, path) => {
                    let mut value = state
                        .local_value_ref(&bindings.get(*slot as usize)?.1)
                        .ok()??;
                    for field in *path {
                        value = state.projection_field(value, field)?;
                        borrowed += 1;
                    }
                    value.clone()
                }
                ProjectionRead::Text(text) => Value::from(*text),
                ProjectionRead::Bool(value) => Value::Bool(*value),
                ProjectionRead::None => Value::None,
            };
            let key = Value::from(*name);
            if let Err(error) =
                output.insert_key(key.clone(), CanonicalDictionaryKey::Value(key), value)
            {
                return Some(Err(error));
            }
        }
        drop(state);
        let result = self.allocate(Object::Dict(output)).map(Value::Object);
        if result.is_ok() {
            self.record_request_profile(|row| {
                row.native_boundary_completed += 1;
                row.native_projection_completed += 1;
                row.native_projection_field_reads += borrowed;
            });
        }
        Some(result)
    }
}
