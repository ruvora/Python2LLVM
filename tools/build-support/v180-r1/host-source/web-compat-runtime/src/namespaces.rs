//! Live type namespaces and PEP 649 module/type annotation descriptors.
use crate::{
    Argument, BoundCall, BuiltinType, CallArgs, FunctionMetadata, Heap, NativeFunction,
    ObjectHandle, ObjectKind, Parameter, ParameterKind, RootGuard, RuntimeError, RuntimeResult,
    Signature, Value,
};

impl Heap {
    fn annotation_module_initializing(&mut self, owner: ObjectHandle) -> RuntimeResult<bool> {
        let Some(spec) = self.get_attr(owner, "__spec__")? else {
            return Ok(false);
        };
        if spec.object().is_none() {
            return Ok(false);
        }
        let _spec = self.root(spec.clone())?;
        match self.get_attribute(spec, "_initializing") {
            Ok(value) => crate::truthy(self, &value.get()?),
            Err(error) if self.error_matches(&error, BuiltinType::AttributeError)? => {
                if let RuntimeError::Raised(exception) = error {
                    self.clear_exception(exception)?;
                }
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }
    pub(crate) fn annotation_callable(&self, value: &Value) -> RuntimeResult<bool> {
        Ok(match value.object() {
            Some(handle) => match self.kind(handle)? {
                ObjectKind::Function
                | ObjectKind::GenericAlias
                | ObjectKind::ConstEvaluator
                | ObjectKind::WeakReference
                | ObjectKind::BoundMethod
                | ObjectKind::StaticMethod
                | ObjectKind::MethodDescriptor
                | ObjectKind::ClassMethodDescriptor
                | ObjectKind::WrapperDescriptor
                | ObjectKind::MethodWrapper
                | ObjectKind::Type => true,
            ObjectKind::WeakProxy => self.weak_proxy_info(handle)?.callable,
                ObjectKind::Instance
                | ObjectKind::Exception
                | ObjectKind::IntSubclass
                | ObjectKind::UnicodeSubclass => self
                    .lookup_type_attr(self.instance_class(handle)?, "__call__")?
                    .is_some(),
                _ => false,
            },
            _ => false,
        })
    }
    /// This path is used only by attribute dispatch. Raw globals/dict writes
    /// retain their direct STORE_NAME semantics.
    pub(crate) fn owner_annotation_attribute(
        &mut self,
        owner: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let _owner = self.root(Value::Object(owner))?;
        let is_type = self.kind(owner)? == ObjectKind::Type;
        if is_type && self.builtin_class_identity(owner)?.is_some() {
            return Err(RuntimeError::AttributeMissing {
                object: owner,
                name: name.into(),
            });
        }
        if name == "__annotate__" {
            if let Some(value) = self.get_attr(owner, "__annotate__")? {
                return self.root(value);
            }
            let key = if is_type {
                "__annotate_func__"
            } else {
                "__annotate__"
            };
            let value = self.get_attr(owner, key)?.unwrap_or(Value::None);
            self.set_attr(owner, key, value.clone())?;
            return self.root(value);
        }
        debug_assert_eq!(name, "__annotations__");
        if let Some(value) = self.get_attr(owner, "__annotations__")? {
            return self.root(value);
        }
        let cache = if is_type {
            "__annotations_cache__"
        } else {
            "__annotations__"
        };
        if is_type {
            if let Some(value) = self.get_attr(owner, cache)? {
                return self.root(value);
            }
        }
        let initializing = !is_type && self.annotation_module_initializing(owner)?;
        let annotate = self.owner_annotation_attribute(owner, "__annotate__")?;
        let callable = annotate.get()?;
        let result = if self.annotation_callable(&callable)? {
            let _depth = self.begin_annotation_evaluation()?;
            let result = self.call(
                callable.object().unwrap(),
                CallArgs {
                    arguments: vec![Argument::Positional(Value::from(1))],
                },
            )?;
            let value = result.get()?;
            if !matches!(&value,Value::Object(dictionary) if self.kind(*dictionary)?==ObjectKind::Dict)
            {
                return Err(RuntimeError::TypeError(format!(
                    "__annotate__ returned non-dict of type '{}'",
                    self.type_metadata(self.type_of(&value)?)?.name
                )));
            }
            result
        } else {
            self.root(Value::Object(self.dict()?))?
        };
        if !initializing {
            self.set_attr(owner, cache, result.get()?)?;
        }
        Ok(result)
    }
    pub(crate) fn set_owner_annotation_attribute(
        &mut self,
        owner: ObjectHandle,
        name: &str,
        value: Value,
    ) -> RuntimeResult<()> {
        let _roots = [self.root(Value::Object(owner))?, self.root(value.clone())?];
        let is_type = self.kind(owner)? == ObjectKind::Type;
        if is_type && self.builtin_class_identity(owner)?.is_some() {
            return Err(RuntimeError::TypeError(format!(
                "cannot set '{name}' attribute of immutable type '{}'",
                self.type_metadata(owner)?.name
            )));
        }
        if name == "__annotate__" {
            if !matches!(value, Value::None) && !self.annotation_callable(&value)? {
                return Err(RuntimeError::TypeError(
                    "__annotate__ must be callable or None".into(),
                ));
            }
            if !matches!(value, Value::None) {
                self.remove_attr(
                    owner,
                    if is_type {
                        "__annotations_cache__"
                    } else {
                        "__annotations__"
                    },
                )?;
            }
            return self.set_attr(
                owner,
                if is_type {
                    "__annotate_func__"
                } else {
                    "__annotate__"
                },
                value,
            );
        }
        let cache = if is_type && self.get_attr(owner, "__annotations__")?.is_none() {
            "__annotations_cache__"
        } else {
            "__annotations__"
        };
        self.set_attr(owner, cache, value)?;
        self.remove_attr(owner, "__annotate__")?;
        if is_type {
            self.remove_attr(owner, "__annotate_func__")?;
        }
        Ok(())
    }
    pub(crate) fn delete_owner_annotation_attribute(
        &self,
        owner: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<()> {
        let _owner = self.root(Value::Object(owner))?;
        if name == "__annotate__" {
            return Err(RuntimeError::TypeError(
                "cannot delete __annotate__ attribute".into(),
            ));
        }
        let is_type = self.kind(owner)? == ObjectKind::Type;
        if self.get_attr(owner, "__annotations__")?.is_none()
            && (!is_type || self.get_attr(owner, "__annotations_cache__")?.is_none())
        {
            return Err(RuntimeError::AttributeMissing {
                object: owner,
                name: name.into(),
            });
        }
        for key in ["__annotations__", "__annotate__"] {
            self.remove_attr(owner, key)?;
        }
        if is_type {
            for key in ["__annotations_cache__", "__annotate_func__"] {
                self.remove_attr(owner, key)?;
            }
        }
        Ok(())
    }
    pub(crate) fn mapping_proxy_attribute(
        &mut self,
        proxy: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        if name == "__class__" {
            return self.root(Value::Object(self.builtin_type(BuiltinType::MappingProxy)?));
        }
        let (parameters, code): (_, crate::NativeCode) = match name {
            "copy" => (vec![], proxy_copy),
            "get" => (
                vec![
                    Parameter::required("key", ParameterKind::PositionalOnly),
                    Parameter::defaulted("default", ParameterKind::PositionalOnly, Value::None),
                ],
                proxy_get,
            ),
            "keys" | "items" | "values" => {
                return self.dictionary_proxy_view_method(proxy,name);
            }
            _ => {
                return Err(RuntimeError::AttributeMissing {
                    object: proxy,
                    name: name.into(),
                });
            }
        };
        let method = self.builtin_function(NativeFunction {
            code,
            environment: Some(proxy),
            metadata: FunctionMetadata {
                name: name.into(),
                qualname: format!("mappingproxy.{name}"),
                module: "builtins".into(),
                signature: Signature {
                    parameters,
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        self.root(Value::Object(method))
    }
}
fn proxy_get(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    Ok(heap
        .dict_get(
            heap.mapping_proxy_dictionary(environment.unwrap())?,
            call.get("key").unwrap(),
        )?
        .unwrap_or_else(|| call.get("default").unwrap().clone()))
}
fn proxy_copy(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _call: BoundCall,
) -> RuntimeResult<Value> {
    let source = heap.mapping_proxy_dictionary(environment.unwrap())?;
    let result = heap.dict()?;
    let _result = heap.root(Value::Object(result))?;
    for (key, value) in heap.dict_items(source)? {
        heap.dict_set(result, key, value)?;
    }
    Ok(Value::Object(result))
}
