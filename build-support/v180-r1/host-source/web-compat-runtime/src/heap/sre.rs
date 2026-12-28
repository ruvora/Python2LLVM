use super::*;
impl Heap {
    pub(crate) fn cache_regex_match_regs(
        &self,
        handle: ObjectHandle,
        tuple: ObjectHandle,
    ) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::RegexMatch(info) = state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected native re.Match".into()));
        };
        info.regs_cache = Some(tuple);
        Ok(())
    }
    pub(crate) fn allocate_regex_pattern(
        &self,
        info: crate::NativeRegexPatternInfo,
    ) -> RuntimeResult<ObjectHandle> {
        self.allocate(Object::RegexPattern(info))
    }
    pub(crate) fn allocate_regex_match(
        &self,
        info: crate::NativeRegexMatchInfo,
    ) -> RuntimeResult<ObjectHandle> {
        self.allocate(Object::RegexMatch(info))
    }
    pub fn regex_pattern_info(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<crate::NativeRegexPatternInfo> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::RegexPattern(info) = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError("expected native re.Pattern".into()));
        };
        let info = info.clone();
        drop(state);
        self.pin_values(&info.edges())?;
        Ok(info)
    }
    pub fn regex_match_info(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<crate::NativeRegexMatchInfo> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::RegexMatch(info) = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError("expected native re.Match".into()));
        };
        let info = info.clone();
        drop(state);
        self.pin_values(&info.edges())?;
        Ok(info)
    }
}
