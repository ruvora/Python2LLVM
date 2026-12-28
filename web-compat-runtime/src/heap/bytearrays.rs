use super::*;
use std::cell::Cell;

#[derive(Clone, Debug)]
pub(super) struct MutableBytes {
    bytes: Vec<u8>,
    exports: Rc<Cell<usize>>,
}

/// Derived views share an export. The last view releases it even when swept.
#[derive(Debug)]
pub(crate) struct ByteArrayExport(Rc<Cell<usize>>);

impl Drop for ByteArrayExport {
    fn drop(&mut self) {
        self.0.set(self.0.get() - 1);
    }
}

impl Heap {
    pub(crate) fn bytearray(&self, bytes: Vec<u8>) -> RuntimeResult<ObjectHandle> {
        self.allocate(Object::ByteArray(MutableBytes {
            bytes,
            exports: Rc::new(Cell::new(0)),
        }))
    }

    pub(crate) fn bytearray_data<T>(
        &self,
        handle: ObjectHandle,
        read: impl FnOnce(&[u8]) -> T,
    ) -> RuntimeResult<T> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        match state.slots[index].object.as_ref().unwrap() {
            Object::ByteArray(buffer) => Ok(read(&buffer.bytes)),
            _ => Err(RuntimeError::TypeError("expected bytearray".into())),
        }
    }

    pub(crate) fn mutate_bytearray<T>(
        &self,
        handle: ObjectHandle,
        changes_length: bool,
        mutate: impl FnOnce(&mut Vec<u8>) -> RuntimeResult<T>,
    ) -> RuntimeResult<T> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        match state.slots[index].object.as_mut().unwrap() {
            Object::ByteArray(buffer) => {
                if changes_length && buffer.exports.get() != 0 {
                    return Err(RuntimeError::BufferError(
                        "Existing exports of data: object cannot be re-sized".into(),
                    ));
                }
                mutate(&mut buffer.bytes)
            }
            _ => Err(RuntimeError::TypeError("expected bytearray".into())),
        }
    }

    pub(crate) fn export_bytearray(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<(usize, Rc<ByteArrayExport>)> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Some(Object::ByteArray(buffer)) = state.slots[index].object.as_ref() else {
            return Err(RuntimeError::TypeError("expected bytearray".into()));
        };
        buffer.exports.set(buffer.exports.get() + 1);
        Ok((
            buffer.bytes.len(),
            Rc::new(ByteArrayExport(buffer.exports.clone())),
        ))
    }
}
