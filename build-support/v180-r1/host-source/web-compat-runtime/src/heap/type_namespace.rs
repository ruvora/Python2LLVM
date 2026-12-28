//! Real type namespace storage and read-only live aliases.
use super::*;

pub(crate) struct AnnotationEvaluation {
    heap: Heap,
}
impl Drop for AnnotationEvaluation {
    fn drop(&mut self) {
        if let Ok(mut state) = self.heap.state.try_borrow_mut() {
            state.annotation_depth -= 1;
        }
    }
}

impl Heap {
    pub(crate) fn type_primary_base(&self, class: ObjectHandle) -> RuntimeResult<Option<ObjectHandle>> {
        let bases = self.type_metadata(class)?.bases;
        let Some((&first, others)) = bases.split_first() else { return Ok(None) };
        if others.is_empty() {
            return Ok(Some(first));
        }
        let object = self.builtin_type(BuiltinType::Object)?;
        let mut best = first;
        let mut best_layout = self.type_solid_base(first, object)?;
        for &base in others {
            let layout = self.type_solid_base(base, object)?;
            if self.is_subclass(best_layout, layout)? {
                continue;
            }
            if !self.is_subclass(layout, best_layout)? {
                return Err(RuntimeError::TypeError(
                    "multiple bases have instance lay-out conflict".into(),
                ));
            }
            best = base;
            best_layout = layout;
        }
        Ok(Some(best))
    }

    fn type_solid_base(&self, class: ObjectHandle, object: ObjectHandle) -> RuntimeResult<ObjectHandle> {
        let layout = self.type_slot_layout(class)?;
        let mut solid = layout.solid_base.unwrap_or(object);
        // Some intrinsic layouts predate the shared slot layout record.
        // Recognize their actual cached class handles along the same MRO.
        for base in self.type_mro(class)? {
            if self.cached_builtin_kind(base)?.is_some_and(intrinsic_solid_base) {
                if self.is_subclass(base, solid)? {
                    solid = base;
                }
                break;
            }
        }
        Ok(solid)
    }

    pub(crate) fn clear_type_descriptors(&self, class: ObjectHandle) -> RuntimeResult<()> {
        let _class = self.root(Value::Object(class))?;
        let namespace = self.type_dictionary(class)?;
        let dictionary = self.dict_remove(namespace, &Value::from("__dict__"))?;
        self.dict_remove(namespace, &Value::from("__weakref__"))?;
        if dictionary.is_some() {
            let mut state = self
                .state
                .try_borrow_mut()
                .map_err(|_| RuntimeError::BorrowConflict)?;
            let index = state.validate_handle(class)?;
            let Object::Type { instance_dict_descriptor_removed, .. } =
                state.slots[index].object.as_mut().unwrap()
            else {
                unreachable!("validated type namespace")
            };
            *instance_dict_descriptor_removed = true;
        }
        Ok(())
    }

    pub(crate) fn has_cleared_instance_dict_descriptor(
        &self,
        class: ObjectHandle,
    ) -> RuntimeResult<bool> {
        let mro = self.type_mro(class)?;
        let state = self.state.try_borrow().map_err(|_| RuntimeError::BorrowConflict)?;
        for base in mro {
            let index = state.validate_handle(base)?;
            if matches!(state.slots[index].object.as_ref(),
                Some(Object::Type { instance_dict_descriptor_removed: true, .. }))
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Materialize the public MRO tuple once from the actual type metadata.
    /// The type and its tuple keep each other alive through the ordinary GC.
    pub(crate) fn type_mro_tuple(&self, handle: ObjectHandle) -> RuntimeResult<ObjectHandle> {
        let _owner = self.root(Value::Object(handle))?;
        {
            let state = self
                .state
                .try_borrow()
                .map_err(|_| RuntimeError::BorrowConflict)?;
            let index = state.validate_handle(handle)?;
            match state.slots[index].object.as_ref().unwrap() {
                Object::Type {
                    mro_tuple: Some(tuple),
                    ..
                } => return Ok(*tuple),
                Object::Type { .. } => {}
                _ => return Err(RuntimeError::TypeError("expected type".into())),
            }
        }
        let values = self
            .type_mro(handle)?
            .into_iter()
            .map(Value::Object)
            .collect();
        let tuple = self.tuple(values)?;
        let _tuple = self.root(Value::Object(tuple))?;
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::Type { mro_tuple, .. } = state.slots[index].object.as_mut().unwrap() else {
            unreachable!()
        };
        Ok(*mro_tuple.get_or_insert(tuple))
    }

    pub fn type_qualname(&self, handle: ObjectHandle) -> RuntimeResult<String> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        match state.slots[index].object.as_ref().unwrap() {
            Object::Type { qualname, .. } => Ok(qualname.clone()),
            _ => Err(RuntimeError::TypeError("expected type".into())),
        }
    }
    pub(crate) fn set_type_name(
        &self,
        handle: ObjectHandle,
        name: &str,
        value: Value,
    ) -> RuntimeResult<()> {
        let Value::Unicode(value) = value else {
            return Err(RuntimeError::TypeError(format!(
                "can only assign string to {}.{name}, not '{}'",
                self.type_metadata(handle)?.name,
                self.type_metadata(self.type_of(&value)?)?.name
            )));
        };
        if name == "__name__" && value.contains('\0') {
            return Err(RuntimeError::ValueError(
                "type name must not contain null characters".into(),
            ));
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::Type {
            metadata, qualname, ..
        } = state.slots[index].object.as_mut().unwrap()
        else {
            return Err(RuntimeError::TypeError("expected type".into()));
        };
        if name == "__name__" {
            metadata.name = value.to_string();
        } else {
            *qualname = value.to_string();
        }
        Ok(())
    }
    pub(crate) fn begin_annotation_evaluation(&self) -> RuntimeResult<AnnotationEvaluation> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        // Reentrant callbacks are valid. Bound only native stack exhaustion;
        // the general Python recursion-limit facility is a later boundary.
        if state.annotation_depth >= 32 {
            return Err(RuntimeError::Unsupported(
                "annotation evaluation reached the native recursion safety limit; Python recursion-limit semantics are not implemented",
            ));
        }
        state.annotation_depth += 1;
        Ok(AnnotationEvaluation { heap: self.clone() })
    }
    /// Return the type's actual mutable storage, materializing it once.
    /// Raw dictionary writes deliberately bypass Python attribute descriptors.
    pub fn type_dictionary(&self, handle: ObjectHandle) -> RuntimeResult<ObjectHandle> {
        let _owner = self.root(Value::Object(handle))?;
        let attributes = {
            let state = self
                .state
                .try_borrow()
                .map_err(|_| RuntimeError::BorrowConflict)?;
            let index = state.validate_handle(handle)?;
            match state.slots[index].object.as_ref().unwrap() {
                Object::Type {
                    dictionary: Some(dictionary),
                    ..
                } => return Ok(*dictionary),
                Object::Type { attributes, .. } => attributes.clone(),
                _ => return Err(RuntimeError::TypeError("expected type".into())),
            }
        };
        let dictionary = self.dict()?;
        let _dictionary = self.root(Value::Object(dictionary))?;
        for (name, value) in attributes {
            self.dict_set(dictionary, Value::from(name), value)?;
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::Type {
            attributes,
            dictionary: storage,
            ..
        } = state.slots[index].object.as_mut().unwrap()
        else {
            unreachable!()
        };
        *storage = Some(dictionary);
        attributes.clear();
        Ok(dictionary)
    }

    pub(crate) fn type_dictionary_proxy(&self, handle: ObjectHandle) -> RuntimeResult<ObjectHandle> {
        let _owner = self.root(Value::Object(handle))?;
        self.mapping_proxy(self.type_dictionary(handle)?)
    }

    /// A read-only view with the same live dictionary, never a snapshot.
    pub fn mapping_proxy(&self, dictionary: ObjectHandle) -> RuntimeResult<ObjectHandle> {
        if self.kind(dictionary)? != ObjectKind::Dict {
            return Err(RuntimeError::Unsupported(
                "native mappingproxy currently requires an actual dict backing",
            ));
        }
        self.allocate(Object::MappingProxy(dictionary))
    }
    pub fn mapping_proxy_dictionary(&self, proxy: ObjectHandle) -> RuntimeResult<ObjectHandle> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(proxy)?;
        let Object::MappingProxy(dictionary) = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError("expected mappingproxy".into()));
        };
        let dictionary = *dictionary;
        drop(state);
        self.pin_values(&[Value::Object(dictionary)])?;
        Ok(dictionary)
    }
}

fn intrinsic_solid_base(kind: BuiltinType) -> bool {
    matches!(kind,
        BuiltinType::Type | BuiltinType::Int | BuiltinType::Float | BuiltinType::Complex
        | BuiltinType::Str | BuiltinType::Bytes | BuiltinType::ByteArray | BuiltinType::List
        | BuiltinType::Tuple | BuiltinType::Dict | BuiltinType::DefaultDict | BuiltinType::Set
        | BuiltinType::FrozenSet | BuiltinType::Deque | BuiltinType::GenericAlias
        | BuiltinType::Property | BuiltinType::ClassMethod | BuiltinType::StaticMethod
        | BuiltinType::ReferenceType | BuiltinType::Module | BuiltinType::BaseException
        | BuiltinType::BaseExceptionGroup | BuiltinType::SystemExit | BuiltinType::StopIteration
        | BuiltinType::ImportError | BuiltinType::OSError | BuiltinType::SyntaxError
        | BuiltinType::AttributeError | BuiltinType::NameError
    )
}
