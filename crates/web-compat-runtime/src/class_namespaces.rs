//! Class-body namespace operations. Exact dictionaries keep their native fast
//! path; prepared dictionary subclasses observe their actual mapping slots.
use crate::{
    BuiltinType, Heap, ObjectHandle, ObjectKind, RuntimeError, RuntimeResult, Value, delete_item,
    get_item, set_item,
};

impl Heap {
    /// Normal handler completion restores the enclosing handled exception
    /// before class STORE_NAME/DELETE_NAME cleanup callbacks. Error exits keep
    /// the matched exception active, just like CPython's exceptional cleanup.
    pub fn finish_class_handler_cleanup(
        &self,
        guard: &Option<crate::ActiveExceptionGuard>,
        flow: &crate::CapturedFlow,
    ) -> RuntimeResult<()> {
        if flow.is_internal_failure() {
            return Err(flow.error().expect("internal outcome"));
        }
        if flow.error().is_none() {
            if let Some(guard) = guard {
                guard.finish()?;
            }
        }
        Ok(())
    }
    fn exact_class_dictionary(&self, namespace: ObjectHandle) -> RuntimeResult<bool> {
        Ok(self.kind(namespace)? == ObjectKind::Dict
            && self.dictionary_native_class(namespace)?.is_none())
    }
    /// LOAD_NAME and LOAD_CLASSDEREF consult the prepared mapping before their
    /// respective global/builtin or lexical fallback. Only KeyError is a miss.
    pub fn class_namespace_load(
        &self,
        namespace: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<Option<Value>> {
        let _namespace = self.root(Value::Object(namespace))?;
        if self.exact_class_dictionary(namespace)? {
            return self.dict_get(namespace, &Value::from(name));
        }
        match get_item(self, Value::Object(namespace), Value::from(name)) {
            Ok(value) => Ok(Some(value)),
            Err(error) if self.error_matches(&error, BuiltinType::KeyError)? => {
                if let RuntimeError::Raised(exception) = error {
                    self.clear_exception(exception)?;
                }
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }
    /// STORE_NAME ignores a mapping slot's return value, retaining its mutations
    /// and exception identity. No heap borrow spans user code.
    pub fn class_namespace_store(
        &self,
        namespace: ObjectHandle,
        name: &str,
        value: Value,
    ) -> RuntimeResult<()> {
        let _roots = [
            self.root(Value::Object(namespace))?,
            self.root(value.clone())?,
        ];
        if self.exact_class_dictionary(namespace)? {
            return self.dict_set(namespace, Value::from(name), value);
        }
        set_item(self, Value::Object(namespace), Value::from(name), value)
    }
    fn class_namespace_name_error(&self, name: &str) -> RuntimeResult<RuntimeError> {
        let exception = self.builtin_exception(
            BuiltinType::NameError,
            vec![Value::from(format!("name '{name}' is not defined"))],
            None,
        )?;
        let _exception = self.root(Value::Object(exception))?;
        self.set_attr(exception, "name", Value::from(name))?;
        self.prepare_error(self.raise(exception)?)
    }
    /// CPython DELETE_NAME replaces any Python mapping-deletion exception with
    /// NameError. Internal unsupported/heap failures must remain failures.
    pub fn class_namespace_delete(&self, namespace: ObjectHandle, name: &str) -> RuntimeResult<()> {
        let _namespace = self.root(Value::Object(namespace))?;
        let result = if self.exact_class_dictionary(namespace)? {
            if self.dict_remove(namespace, &Value::from(name))?.is_some() {
                return Ok(());
            }
            return Err(self.class_namespace_name_error(name)?);
        } else {
            delete_item(self, Value::Object(namespace), Value::from(name))
        };
        match result {
            Ok(()) => Ok(()),
            Err(error) => match self.prepare_error(error)? {
                RuntimeError::Raised(exception) => {
                    self.clear_exception(exception)?;
                    Err(self.class_namespace_name_error(name)?)
                }
                internal => Err(internal),
            },
        }
    }
    /// Exception-target cleanup uses the actual STORE_NAME None; DELETE_NAME
    /// pair, including callback failures. The caller has restored the proper
    /// handled-exception context before beginning a normal cleanup.
    pub fn class_namespace_clear(&self, namespace: ObjectHandle, name: &str) -> RuntimeResult<()> {
        self.class_namespace_store(namespace, name, Value::None)?;
        self.class_namespace_delete(namespace, name)
    }
}
