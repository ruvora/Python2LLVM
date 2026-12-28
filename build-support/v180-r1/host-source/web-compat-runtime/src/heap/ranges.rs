use super::*;
use num_bigint::BigInt;
use num_traits::{One, Signed, Zero};
impl Heap {
    pub(crate) fn allocate_range(
        &self,
        info: crate::ranges::RangeInfo,
    ) -> RuntimeResult<ObjectHandle> {
        self.allocate(Object::Range(info))
    }
    pub(crate) fn range_info(&self, h: ObjectHandle) -> RuntimeResult<crate::ranges::RangeInfo> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        match state.slots[i].object.as_ref().unwrap() {
            Object::Range(info) => Ok(info.clone()),
            _ => Err(RuntimeError::TypeError("expected range".into())),
        }
    }
    pub(crate) fn new_range_iterator(
        &self,
        h: ObjectHandle,
        reverse: bool,
    ) -> RuntimeResult<Value> {
        let info = self.range_info(h)?;
        let bits = std::mem::size_of::<std::ffi::c_long>() * 8;
        let minimum = -(BigInt::one() << (bits - 1));
        let maximum = (BigInt::one() << (bits - 1)) - 1;
        let fits = |n: &BigInt| n >= &minimum && n <= &maximum;
        let mut long =
            !fits(&info.start) || !fits(&info.stop) || !fits(&info.step) || !fits(&info.length);
        if reverse {
            long |= !fits(&(-&info.step)) || !fits(&(&info.start - &info.step));
        } else if !info.length.is_zero() {
            if info.step.is_positive() {
                long |= info.stop > &maximum - (&info.step - 1);
            } else {
                long |= info.stop < &minimum + (-1 - &info.step);
            }
        }
        let next = if reverse {
            &info.start + (&info.length - 1) * &info.step
        } else {
            info.start.clone()
        };
        let step = if reverse { -info.step } else { info.step };
        Ok(Value::Object(self.allocate(Object::RangeIterator(
            crate::ranges::RangeIteratorInfo {
                next,
                step,
                remaining: info.length,
                long,
            },
        ))?))
    }
    pub(crate) fn range_iterator_info(
        &self,
        h: ObjectHandle,
    ) -> RuntimeResult<crate::ranges::RangeIteratorInfo> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        match state.slots[i].object.as_ref().unwrap() {
            Object::RangeIterator(info) => Ok(info.clone()),
            _ => Err(RuntimeError::TypeError("expected range iterator".into())),
        }
    }
    pub(crate) fn range_iterator_next(&self, h: ObjectHandle) -> RuntimeResult<Option<BigInt>> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        let Object::RangeIterator(info) = state.slots[i].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected range iterator".into()));
        };
        if info.remaining.is_zero() {
            return Ok(None);
        }
        let value = info.next.clone();
        info.next += &info.step;
        info.remaining -= BigInt::one();
        Ok(Some(value))
    }
}
