//! Actual boxed Ellipsis identity, shared once per native heap.
use crate::{BuiltinType, Heap, ObjectHandle, RootGuard, RuntimeError, RuntimeResult, Value};
impl Heap {
    pub(crate) fn set_ellipsis_attribute(
        &self,
        handle: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<()> {
        let exception=self.builtin_exception(BuiltinType::AttributeError,vec![Value::from(format!("'ellipsis' object has no attribute '{name}' and no __dict__ for setting new attributes"))],None)?;
        self.exception_store_attribute_context(exception, "name", Some(Value::from(name)))?;
        self.exception_store_attribute_context(exception, "obj", Some(Value::Object(handle)))?;
        Err(self.raise(exception)?)
    }
    pub(crate) fn ellipsis_attribute(
        &self,
        handle: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        match name {
            "__class__" => self.root(Value::Object(self.builtin_type(BuiltinType::EllipsisType)?)),
            "__doc__" => self.root(Value::from("The type of the Ellipsis singleton.")),
            "__reduce__" | "__reduce_ex__" => Err(RuntimeError::Unsupported(
                "native Ellipsis reduction method wrappers are not implemented",
            )),
            _ => Err(RuntimeError::AttributeMissing {
                object: handle,
                name: name.into(),
            }),
        }
    }
}
