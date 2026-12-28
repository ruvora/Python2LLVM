use super::*;

/// Physical weakref layout. The public snapshot remains NativeWeakReference;
/// neither subclass dictionaries nor slots turn the referent into a GC edge.
#[derive(Clone, Debug)]
pub(crate) struct NativeWeakReferenceObject {
    pub(super) reference: crate::NativeWeakReference,
    pub(super) class: ObjectHandle,
    pub(super) dictionary: Option<ObjectHandle>,
    pub(super) slot_values: Vec<Option<Value>>,
}
impl std::ops::Deref for NativeWeakReferenceObject {
    type Target = crate::NativeWeakReference;
    fn deref(&self) -> &Self::Target {
        &self.reference
    }
}
impl std::ops::DerefMut for NativeWeakReferenceObject {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.reference
    }
}

impl Heap {
    pub(crate) fn allocate_weak_reference(
        &self,
        target: ObjectHandle,
    ) -> RuntimeResult<ObjectHandle> {
        self.allocate_native_weak_reference(target, None)
    }
    pub(crate) fn allocate_native_weak_reference(
        &self,
        target: ObjectHandle,
        callback: Option<Value>,
    ) -> RuntimeResult<ObjectHandle> {
        let class = self.builtin_type(BuiltinType::ReferenceType)?;
        self.allocate_weak_reference_subtype(class, target, callback)
    }
    pub(crate) fn allocate_weak_reference_subtype(
        &self,
        class: ObjectHandle,
        target: ObjectHandle,
        callback: Option<Value>,
    ) -> RuntimeResult<ObjectHandle> {
        let _roots = [
            self.root(Value::Object(class))?,
            self.root(Value::Object(target))?,
        ];
        let _callback = callback
            .as_ref()
            .map(|value| self.root(value.clone()))
            .transpose()?;
        self.validate(&Value::Object(target))?;
        let dictionary = self
            .type_has_instance_dictionary(class)?
            .then(|| self.dict())
            .transpose()?;
        let slot_values = vec![None; self.type_slot_layout(class)?.entries.len()];
        let order = {
            let mut state = self
                .state
                .try_borrow_mut()
                .map_err(|_| RuntimeError::BorrowConflict)?;
            state.owner()?;
            let order = state.next_weak_reference_order;
            state.next_weak_reference_order = order.checked_add(1).ok_or(
                RuntimeError::Unsupported("native weakref ordering identity exhausted"),
            )?;
            order
        };
        self.allocate(Object::WeakReference(NativeWeakReferenceObject {
            reference: crate::NativeWeakReference {
                target,
                hash: None,
                callback,
                cleared: false,
                order,
            },
            class,
            dictionary,
            slot_values,
        }))
    }
    pub fn weak_reference_info(
        &self,
        reference: ObjectHandle,
    ) -> RuntimeResult<crate::NativeWeakReference> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(reference)?;
        let Some(Object::WeakReference(info)) = &state.slots[index].object else {
            return Err(RuntimeError::TypeError(
                "expected a native weak reference".into(),
            ));
        };
        // Callback metadata is strong; the target remains a weak snapshot.
        let info = info.reference.clone();
        drop(state);
        self.pin_values(&info.callback.clone().into_iter().collect::<Vec<_>>())?;
        Ok(info)
    }
    pub(crate) fn weak_reference_class(
        &self,
        reference: ObjectHandle,
    ) -> RuntimeResult<ObjectHandle> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(reference)?;
        let Some(Object::WeakReference(info)) = &state.slots[index].object else {
            return Err(RuntimeError::TypeError(
                "expected a native weak reference".into(),
            ));
        };
        let class = info.class;
        drop(state);
        self.pin_values(&[Value::Object(class)])?;
        Ok(class)
    }
    pub(crate) fn weak_reference_dictionary(
        &self,
        reference: ObjectHandle,
    ) -> RuntimeResult<Option<ObjectHandle>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(reference)?;
        let Some(Object::WeakReference(info)) = &state.slots[index].object else {
            return Err(RuntimeError::TypeError(
                "expected a native weak reference".into(),
            ));
        };
        let dictionary = info.dictionary;
        drop(state);
        self.pin_values(
            &dictionary
                .into_iter()
                .map(Value::Object)
                .collect::<Vec<_>>(),
        )?;
        Ok(dictionary)
    }
    pub(crate) fn replace_weak_reference_dictionary(
        &self,
        reference: ObjectHandle,
        dictionary: ObjectHandle,
    ) -> RuntimeResult<()> {
        if self.kind(dictionary)? != ObjectKind::Dict {
            return Err(RuntimeError::TypeError(
                "__dict__ must be set to a dictionary".into(),
            ));
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(reference)?;
        let Some(Object::WeakReference(info)) = &mut state.slots[index].object else {
            return Err(RuntimeError::TypeError(
                "expected a native weak reference".into(),
            ));
        };
        if info.dictionary.is_none() {
            return Err(RuntimeError::AttributeMissing {
                object: reference,
                name: "__dict__".into(),
            });
        }
        info.dictionary = Some(dictionary);
        Ok(())
    }
    pub(crate) fn cached_weak_reference(
        &self,
        target: ObjectHandle,
    ) -> RuntimeResult<Option<ObjectHandle>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.validate_handle(target)?;
        Ok(state
            .weak_references
            .get(&target)
            .copied()
            .filter(|reference| state.validate_handle(*reference).is_ok()))
    }
    pub(crate) fn cache_weak_reference(
        &self,
        target: ObjectHandle,
        reference: ObjectHandle,
    ) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.validate_handle(target)?;
        state.validate_handle(reference)?;
        state.weak_references.insert(target, reference);
        Ok(())
    }
    pub(crate) fn weak_reference_hash_cache(
        &self,
        reference: ObjectHandle,
        hash: i64,
    ) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(reference)?;
        let Some(Object::WeakReference(info)) = &mut state.slots[index].object else {
            return Err(RuntimeError::TypeError(
                "expected a native weak reference".into(),
            ));
        };
        info.hash = Some(hash);
        Ok(())
    }
}

impl State {
    pub(super) fn clear_dead_weak_references(
        &mut self,
        marked: &[u64],
    ) -> Vec<(ObjectHandle, Value)> {
        let mut callbacks = Vec::new();
        let positions = &self.slots.positions;
        let (heap, owner) = (self.id, self.owner);
        let live = |handle: ObjectHandle| {
            handle.heap == heap && handle.owner == owner && arena::is_marked(positions, marked, handle)
        };
        for (index, slot) in self.slots.entries.iter_mut().enumerate() {
            if marked[index] == 0 {
                continue;
            }
            let info = match slot.object.as_mut().unwrap() {
                Object::WeakReference(info) => &mut info.reference,
                Object::WeakProxy(info) => &mut info.reference,
                Object::Dict(dictionary) => {
                    for key in &mut dictionary.canonical_keys {
                        key.clear_dead_weak_targets(&live);
                    }
                    continue;
                }
                _ => continue,
            };
            if info.cleared || live(info.target) {
                continue;
            }
            info.cleared = true;
            if let Some(callback) = info.callback.take() {
                let handle = ObjectHandle { heap, slot: slot.index, generation: slot.generation, owner };
                callbacks.push((info.target.slot, info.order, handle, callback));
            }
        }
        callbacks.sort_by_key(|(target, order, _, _)| (*target, std::cmp::Reverse(*order)));
        callbacks
            .into_iter()
            .map(|(_, _, handle, callback)| (handle, callback))
            .collect()
    }
}

/// Save pending raise roots across callbacks and their diagnostic writer. The
/// handled-exception stack is left in place: Python callbacks can inspect it.
pub(crate) struct WeakCallbackExceptionScope {
    state: Weak<RefCell<State>>,
    pending: HashSet<ObjectHandle>,
    _roots: Vec<RootGuard>,
}
impl Drop for WeakCallbackExceptionScope {
    fn drop(&mut self) {
        if let Some(state) = self.state.upgrade() {
            if let Ok(mut state) = state.try_borrow_mut() {
                state.pending_errors = std::mem::take(&mut self.pending);
            }
        }
    }
}
impl Heap {
    pub(crate) fn preserve_weak_callback_exception_state(
        &self,
    ) -> RuntimeResult<WeakCallbackExceptionScope> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        let pending = state.pending_errors.clone();
        drop(state);
        let roots = pending
            .iter()
            .map(|h| self.root(Value::Object(*h)))
            .collect::<RuntimeResult<Vec<_>>>()?;
        // Like saving the thread's raised-exception state around a C callback:
        // saved handles remain roots, but are not current pending raise events.
        self.state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?
            .pending_errors
            .clear();
        Ok(WeakCallbackExceptionScope {
            state: Rc::downgrade(&self.state),
            pending,
            _roots: roots,
        })
    }
}
