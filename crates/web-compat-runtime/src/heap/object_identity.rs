use super::*;
impl Heap {
    /// Stable address of this live native object's lazy identity allocation.
    /// The traced object payload can move when the slot vector grows.
    pub fn object_address(&self, handle: ObjectHandle) -> RuntimeResult<usize> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let anchor = state.slots[index]
            .identity_anchor
            .get_or_insert_with(|| Box::new(0u8));
        Ok((&**anchor as *const u8) as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn addresses_are_lazy_stable_distinct_and_cleared_when_collected() {
        let heap = Heap::new();
        heap.list(vec![]).unwrap();
        let first = heap.list(vec![]).unwrap();
        let first_root = heap.root(Value::Object(first)).unwrap();
        let second = heap.list(vec![]).unwrap();
        let _second = heap.root(Value::Object(second)).unwrap();
        assert!(
            heap.state
                .borrow()
                .slots.entries
                .iter()
                .all(|slot| slot.identity_anchor.is_none())
        );
        let address = heap.object_address(first).unwrap();
        assert_ne!(address, heap.object_address(second).unwrap());
        for _ in 0..1000 {
            heap.list(vec![]).unwrap();
        }
        heap.collect().unwrap();
        assert_eq!(address, heap.object_address(first).unwrap());
        drop(first_root);
        heap.collect().unwrap();
        assert!(heap.state.borrow().slots.get(first.slot).is_none());
        assert!(heap.object_address(first).is_err());
        assert!(Heap::new().object_address(second).is_err());
    }
}
