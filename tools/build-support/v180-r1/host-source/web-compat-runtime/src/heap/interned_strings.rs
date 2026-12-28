//! Per-runtime scalar string interning. The table holds weak value references;
//! explicit collection also removes keys whose interned values have expired.
use super::*;
impl Heap {
    pub fn intern_unicode(&self, value: Value) -> RuntimeResult<Value> {
        self.validate(&value)?;
        let Value::Unicode(text) = value else {
            return Err(RuntimeError::TypeError(format!(
                "intern() argument must be str, not {}",
                self.type_metadata(self.type_of(&value)?)?.name
            )));
        };
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        if let Some(existing) = state
            .interned_strings
            .get(text.as_ref())
            .and_then(Weak::upgrade)
        {
            return Ok(Value::Unicode(existing));
        }
        state
            .interned_strings
            .insert(text.to_string(), Rc::downgrade(&text));
        Ok(Value::Unicode(text))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn live_interns_share_buffers_without_turning_the_table_into_a_strong_root() {
        let heap = Heap::new();
        let a = heap.intern_unicode(Value::from("é🙂")).unwrap();
        let b = heap.intern_unicode(Value::from("é🙂")).unwrap();
        let (Value::Unicode(a), Value::Unicode(b)) = (a, b) else {
            unreachable!()
        };
        assert!(Rc::ptr_eq(&a, &b));
        let weak = Rc::downgrade(&a);
        drop(a);
        drop(b);
        assert!(weak.upgrade().is_none());
        heap.collect().unwrap();
        assert!(heap.state.borrow().interned_strings.is_empty());
    }
}
