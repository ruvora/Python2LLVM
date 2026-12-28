use super::*;

pub(crate) struct MappingReprGuard {
    state: Weak<RefCell<State>>,
    key: (u8,ObjectHandle),
}
impl Drop for MappingReprGuard {
    fn drop(&mut self) {
        if let Some(state)=self.state.upgrade() {
            if let Ok(mut state)=state.try_borrow_mut() {state.native_mapping_reprs.remove(&self.key);}
        }
    }
}
impl Heap {
    pub(crate) fn begin_mapping_repr(&self,kind:u8,handle:ObjectHandle)->RuntimeResult<Option<MappingReprGuard>> {
        let mut state=self.state.try_borrow_mut().map_err(|_|RuntimeError::BorrowConflict)?;
        state.validate_handle(handle)?;
        let key=(kind,handle);
        if state.native_mapping_reprs.iter().any(|(_,active)|*active==handle) {return Ok(None);}
        if kind==1 && state.native_mapping_reprs.iter().filter(|(kind,_)|*kind==1).count()>=64 {
            return Err(RuntimeError::Unsupported("deeply nested defaultdict factory repr requires native recursion-limit support"));
        }
        state.native_mapping_reprs.insert(key);
        Ok(Some(MappingReprGuard{state:Rc::downgrade(&self.state),key}))
    }
}
