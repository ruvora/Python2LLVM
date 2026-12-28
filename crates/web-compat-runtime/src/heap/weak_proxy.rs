use super::*;

impl Heap {
    pub(crate) fn allocate_weak_proxy(
        &self,
        target: ObjectHandle,
        callable: bool,
        callback: Option<Value>,
    ) -> RuntimeResult<ObjectHandle> {
        self.validate(&Value::Object(target))?;
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        let order = state.next_weak_reference_order;
        state.next_weak_reference_order = order.checked_add(1).ok_or(RuntimeError::Unsupported(
            "native weakref ordering identity exhausted",
        ))?;
        drop(state);
        self.allocate(Object::WeakProxy(crate::weak_proxy::NativeWeakProxyInfo {
            reference: crate::NativeWeakReference {
                target,
                hash: None,
                callback,
                cleared: false,
                order,
            },
            callable,
        }))
    }
    pub(crate) fn weak_proxy_info(
        &self,
        proxy: ObjectHandle,
    ) -> RuntimeResult<crate::weak_proxy::NativeWeakProxyInfo> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(proxy)?;
        let Some(Object::WeakProxy(info)) = &state.slots[index].object else {
            return Err(RuntimeError::TypeError("expected a weak proxy".into()));
        };
        let info = info.clone();
        drop(state);
        self.pin_values(
            &info
                .reference
                .callback
                .clone()
                .into_iter()
                .collect::<Vec<_>>(),
        )?;
        Ok(info)
    }
    pub(crate) fn cached_weak_proxy(
        &self,
        target: ObjectHandle,
    ) -> RuntimeResult<Option<ObjectHandle>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.validate_handle(target)?;
        Ok(state
            .weak_proxies
            .get(&target)
            .copied()
            .filter(|h| state.validate_handle(*h).is_ok()))
    }
    pub(crate) fn cache_weak_proxy(
        &self,
        target: ObjectHandle,
        proxy: ObjectHandle,
    ) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.validate_handle(target)?;
        state.validate_handle(proxy)?;
        state.weak_proxies.insert(target, proxy);
        Ok(())
    }
    /// Strong snapshots of the weak-reference objects, never of the referent.
    pub fn weak_references_for(&self, target: &Value) -> RuntimeResult<Vec<Value>> {
        self.validate(target)?;
        let Some(target) = target.object() else {
            return Ok(Vec::new());
        };
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let mut refs = Vec::new();
        for slot in &state.slots.entries {
            let index = slot.index;
            let (info, proxy, canonical) = match slot.object.as_ref() {
                Some(Object::WeakReference(info)) => (&info.reference, false, state.builtin_types.get(&BuiltinType::ReferenceType) == Some(&info.class)),
                Some(Object::WeakProxy(info)) => (&info.reference, true, true),
                _ => continue,
            };
            if info.target != target || info.cleared {
                continue;
            }
            let rank = if info.callback.is_none() && canonical {
                if proxy {
                    1
                } else {
                    0
                }
            } else {
                2
            };
            refs.push((
                rank,
                std::cmp::Reverse(info.order),
                Value::Object(ObjectHandle {
                    heap: state.id,
                    slot: index,
                    generation: slot.generation,
                    owner: state.owner,
                }),
            ));
        }
        refs.sort_by_key(|(rank, order, _)| (*rank, *order));
        let values = refs.into_iter().map(|(_, _, v)| v).collect::<Vec<_>>();
        drop(state);
        self.pin_values(&values)?;
        Ok(values)
    }
}
