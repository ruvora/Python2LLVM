//! Python function storage. Descriptor metadata and the ordinary attribute dict
//! are separate, and binding reads live defaults rather than stale signatures.
use super::*;
use crate::{FunctionMetadata, NativeCode, ParameterKind, Signature};

pub(super) struct NativeInvocation {
    pub(super) code: NativeCode,
    pub(super) environment: Option<ObjectHandle>,
    pub(super) builtins: Option<Value>,
    pub(super) annotation_context: Option<ObjectHandle>,
}

impl FunctionObject {
    pub(super) fn visit_handles(&self, visit: impl FnMut(ObjectHandle)) {
        self.native
            .handles()
            .chain(self.builtins.as_ref().and_then(Value::object))
            .chain(self.builtin_receiver.as_ref().and_then(Value::object))
            .chain(
                [
                    self.dictionary,
                    self.annotations,
                    self.annotate,
                    self.type_parameters,
                    self.defaults,
                    self.keyword_defaults,
                    self.globals,
                    self.closure,
                    self.code,
                    self.annotation_context,
                    self.exposed_globals,
                ]
                .into_iter()
                .flatten(),
            )
            .chain([&self.module, &self.doc, &self.name_value, &self.qualname_value]
                .into_iter().filter_map(Value::object))
            .for_each(visit);
    }
}
impl Heap {
    /// Actual managed function slot, independent of public __dict__ entries.
    pub fn function_type_parameters(&self, handle: ObjectHandle) -> RuntimeResult<ObjectHandle> {
        let _function = self.root(Value::Object(handle))?;
        let function = self.function_object(handle)?;
        if function.builtin {
            return Err(RuntimeError::AttributeMissing {
                object: handle,
                name: "__type_params__".into(),
            });
        }
        if let Some(parameters) = function.type_parameters {
            return Ok(parameters);
        }
        let tuple = self.tuple(vec![])?;
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::Function(function) = state.slots[index].object.as_mut().unwrap() else {
            unreachable!()
        };
        function.type_parameters = Some(tuple);
        Ok(tuple)
    }
    pub fn check_annotation_format(&self, format: Value) -> RuntimeResult<()> {
        let greater =
            crate::compare_values(self, format, Value::from(2), crate::Comparison::Greater)?;
        if crate::truthy(self, &greater)? {
            let error = self.builtin_exception(BuiltinType::NotImplementedError, vec![], None)?;
            return Err(self.raise(error)?);
        }
        Ok(())
    }
    pub fn builtin_function(&self, function: NativeFunction) -> RuntimeResult<ObjectHandle> {
        self.allocate_function(function, true, None, None)
    }
    /// Native functions can have a lexical environment distinct from globals.
    /// Source emission uses source_function to capture annotation environments.
    pub fn function_with_globals(
        &self,
        function: NativeFunction,
        globals: ObjectHandle,
        closure: Option<ObjectHandle>,
    ) -> RuntimeResult<ObjectHandle> {
        if self.kind(globals)? != ObjectKind::Module {
            return Err(RuntimeError::TypeError(
                "function globals must be a module namespace".into(),
            ));
        }
        if let Some(closure) = closure {
            if !matches!(self.kind(closure)?, ObjectKind::Tuple | ObjectKind::StatResult | ObjectKind::SysFlags | ObjectKind::TimeStruct) {
                return Err(RuntimeError::TypeError(
                    "function closure must be a tuple".into(),
                ));
            }
            for value in self.tuple_items(closure)? {
                if !matches!(value, Value::Object(cell) if self.kind(cell)? == ObjectKind::Cell) {
                    return Err(RuntimeError::TypeError(
                        "function closure entries must be cells".into(),
                    ));
                }
            }
        }
        self.allocate_function(function, false, Some(globals), closure)
    }
    pub fn source_function(
        &self,
        function: NativeFunction,
        globals: ObjectHandle,
        closure: Option<ObjectHandle>,
    ) -> RuntimeResult<ObjectHandle> {
        let handle = self.function_with_globals(function, globals, closure)?;
        if let Some(context) = self.current_annotation_context()? {
            let _function = self.root(Value::Object(handle))?;
            let info = self.annotation_context_info(context)?;
            let builtins = match self.dict_get(info.lookup_dict, &Value::from("__builtins__"))? {
                Some(value) => value,
                None => self
                    .current_frame_builtins()?
                    .unwrap_or(info.captured_builtins),
            };
            let module = self
                .dict_get(info.lookup_dict, &Value::from("__name__"))?
                .unwrap_or(Value::None);
            let mut state = self
                .state
                .try_borrow_mut()
                .map_err(|_| RuntimeError::BorrowConflict)?;
            let index = state.validate_handle(handle)?;
            let Object::Function(function) = state.slots[index].object.as_mut().unwrap() else {
                unreachable!()
            };
            function.annotation_context = Some(context);
            function.exposed_globals = Some(info.lookup_dict);
            function.builtins = Some(builtins);
            function.module = module;
        }
        Ok(handle)
    }
    pub(super) fn allocate_function(
        &self,
        mut native: NativeFunction,
        builtin: bool,
        explicit_globals: Option<ObjectHandle>,
        closure: Option<ObjectHandle>,
    ) -> RuntimeResult<ObjectHandle> {
        native.metadata.signature.validate()?;
        let mut roots = Vec::new();
        for value in native.edges() {
            roots.push(self.root(value)?);
        }
        if let Some(globals) = explicit_globals {
            roots.push(self.root(Value::Object(globals))?);
        }
        if let Some(closure) = closure {
            roots.push(self.root(Value::Object(closure))?);
        }
        let globals = if let Some(globals) = explicit_globals {
            Some(globals)
        } else if let Some(environment) = native.environment {
            if self.kind(environment)? == ObjectKind::Module {
                Some(environment)
            } else {
                None
            }
        } else {
            None
        };
        let builtins = if let Some(globals) = globals {
            match self.get_attr(globals, "__builtins__")? {
                Some(value) => Some(value),
                None => self.current_frame_builtins()?,
            }
        } else if native.environment.is_some() {
            self.current_frame_builtins()?
        } else {
            None
        };
        let module = if let Some(globals) = globals {
            self.get_attr(globals, "__name__")?.unwrap_or_else(|| {
                if explicit_globals.is_some() {
                    Value::None
                } else {
                    Value::from(native.metadata.module.clone())
                }
            })
        } else {
            Value::from(native.metadata.module.clone())
        };
        let positional = native
            .metadata
            .signature
            .parameters
            .iter()
            .filter(|parameter| parameter.kind != ParameterKind::KeywordOnly)
            .filter_map(|parameter| parameter.default.clone())
            .collect::<Vec<_>>();
        let defaults = if positional.is_empty() {
            None
        } else {
            let tuple = self.tuple(positional)?;
            roots.push(self.root(Value::Object(tuple))?);
            Some(tuple)
        };
        let keyword_values = native
            .metadata
            .signature
            .parameters
            .iter()
            .filter(|parameter| parameter.kind == ParameterKind::KeywordOnly)
            .filter_map(|parameter| {
                parameter
                    .default
                    .clone()
                    .map(|value| (parameter.name.clone(), value))
            })
            .collect::<Vec<_>>();
        let keyword_defaults = if keyword_values.is_empty() {
            None
        } else {
            let dictionary = self.dict()?;
            roots.push(self.root(Value::Object(dictionary))?);
            for (name, value) in keyword_values {
                self.dict_set(dictionary, Value::from(name), value)?;
            }
            Some(dictionary)
        };
        let annotations = if native.metadata.annotations.is_empty() {
            None
        } else {
            let dictionary = self.dict()?;
            roots.push(self.root(Value::Object(dictionary))?);
            for (name, value) in &native.metadata.annotations {
                self.dict_set(dictionary, Value::from(name.clone()), value.clone())?;
            }
            Some(dictionary)
        };
        let dictionary = if let Some(wrapped) = native.metadata.wrapped {
            let dictionary = self.dict()?;
            roots.push(self.root(Value::Object(dictionary))?);
            self.dict_set(
                dictionary,
                Value::from("__wrapped__"),
                Value::Object(wrapped),
            )?;
            Some(dictionary)
        } else {
            None
        };
        // These values now have one actual storage location. Retaining the
        // original vectors would keep replaced defaults/annotations alive.
        for parameter in &mut native.metadata.signature.parameters {
            parameter.default = None;
        }
        native.metadata.annotations.clear();
        native.metadata.wrapped = None;
        self.allocate(Object::Function(Box::new(FunctionObject {
            name_value:Value::from(native.metadata.name.clone()),
            qualname_value:Value::from(native.metadata.qualname.clone()),
            native,
            builtins,
            builtin,
            builtin_bound_descriptor: false,
            builtin_receiver: None,
            annotation_context: None,
            exposed_globals: None,
            dictionary,
            annotations,
            annotate: None,
            type_parameters: None,
            defaults,
            keyword_defaults,
            module,
            doc: Value::None,
            globals,
            closure,
            code: None,
        })))
    }
    pub(super) fn function_object(&self, handle: ObjectHandle) -> RuntimeResult<FunctionObject> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        match state.slots[index].object.as_ref().unwrap() {
            Object::Function(function) => Ok(function.as_ref().clone()),
            _ => Err(RuntimeError::TypeError("expected function".into())),
        }
    }
    /// Host setup for a fake-environment invocation of already compiled code.
    /// The original function, lexical cells and mutable default aliases remain
    /// intact. This never parses or executes source or Python bytecode.
    pub fn clone_annotation_function(
        &self,
        primary: ObjectHandle,
        context: ObjectHandle,
        exposed_globals: ObjectHandle,
        builtins: Value,
        closure: Option<ObjectHandle>,
    ) -> RuntimeResult<ObjectHandle> {
        let _primary = self.root(Value::Object(primary))?;
        self.validate(&Value::Object(context))?;
        if self.kind(exposed_globals)? != ObjectKind::Dict {
            return Err(RuntimeError::TypeError(
                "annotation globals must be a dictionary".into(),
            ));
        }
        self.validate(&builtins)?;
        let mut function = self.function_object(primary)?;
        if function.builtin || function.code.is_none() {
            return Err(RuntimeError::Unsupported(
                "fake annotation environments require an actual source native function",
            ));
        }
        let globals = function.globals.ok_or(RuntimeError::Unsupported(
            "native annotation function has no source globals",
        ))?;
        match (function.closure, closure) {
            (None, None) => function.native.environment = Some(globals),
            (Some(original), Some(replacement)) => {
                if self.tuple_len(original)? != self.tuple_len(replacement)? {
                    return Err(RuntimeError::ValueError(
                        "annotation closure has a different cell count".into(),
                    ));
                }
                function.native.environment = Some(self.closure_environment(globals, replacement)?);
            }
            _ => {
                return Err(RuntimeError::ValueError(
                    "annotation closure does not match the source function".into(),
                ));
            }
        }
        let code = self.code_info(function.code.unwrap())?;
        (function.name_value,function.qualname_value)=self.code_name_values(function.code.unwrap())?;
        function.native.metadata.name = code.name;
        function.native.metadata.qualname = code.qualname;
        function.module = self
            .dict_get(exposed_globals, &Value::from("__name__"))?
            .unwrap_or(Value::None);
        function.native.metadata.module = if let Value::Unicode(name) = &function.module {
            name.to_string()
        } else {
            String::new()
        };
        function.dictionary = None;
        function.annotations = None;
        function.annotate = None;
        function.type_parameters = None;
        function.doc = Value::None;
        function.builtin_receiver = None;
        function.annotation_context = Some(context);
        function.exposed_globals = Some(exposed_globals);
        function.builtins = Some(builtins);
        function.closure = closure;
        self.allocate(Object::Function(Box::new(function)))
    }
    pub fn call_annotation_evaluator(
        &mut self,
        primary: ObjectHandle,
        context: ObjectHandle,
    ) -> RuntimeResult<RootGuard> {
        let _context = self.root(Value::Object(context))?;
        let info = self.annotation_context_info(context)?;
        let function = self.clone_annotation_function(
            primary,
            context,
            info.lookup_dict,
            info.captured_builtins,
            info.fake_closure,
        )?;
        let _function = self.root(Value::Object(function))?;
        let mut arguments = CallArgs::default();
        arguments.positional(Value::Object(self.annotation_format(2)?));
        self.call(function, arguments)
    }
    pub fn function_is_builtin(&self, handle: ObjectHandle) -> RuntimeResult<bool> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        match state.slots[index].object.as_ref().unwrap() {
            Object::Function(function) => Ok(function.builtin),
            _ => Err(RuntimeError::TypeError("expected function".into())),
        }
    }

    /// A guarded direct call only admits the compiled function in the same
    /// live module. Rebinding or a reconstructed callable uses source dispatch.
    pub fn source_native_callee_is(&self, globals: ObjectHandle, name: &str, key: &str, expected: NativeCode) -> bool {
        let Ok(state) = self.state.try_borrow() else { return false };
        let Ok(index) = state.validate_handle(globals) else { return false };
        let Some(Object::Module { dictionary: Some(dictionary), .. }) = state.slots[index].object.as_ref() else { return false };
        let Ok(index) = state.validate_handle(*dictionary) else { return false };
        let Some(Object::Dict(dictionary)) = state.slots[index].object.as_ref() else { return false };
        if dictionary.native_class.is_some() {
            return false;
        }
        let lookup_key = CanonicalDictionaryKey::Value(Value::from(name));
        if dictionary.requires_python_lookup(&lookup_key) {
            return false;
        }
        let Some(position) = dictionary.dictionary_key_position(&lookup_key) else { return false };
        let Some(handle) = dictionary.entries[position].1.object() else { return false };
        let Ok(index) = state.validate_handle(handle) else { return false };
        let Some(Object::Function(function)) = state.slots[index].object.as_ref() else { return false };
        if function.globals != Some(globals) || function.native.environment != Some(globals)
            || !std::ptr::fn_addr_eq(function.native.code, expected)
        {
            return false;
        }
        let Some(code) = function.code else { return false };
        let Ok(index) = state.validate_handle(code) else { return false };
        matches!(state.slots[index].object.as_ref(), Some(Object::Code(code)) if code.metadata.native_key == key)
    }

    pub fn native_text_callee_is(&self, globals: ObjectHandle, name: &str, key: &str, expected: NativeCode) -> bool {
        self.source_native_callee_is(globals, name, key, expected)
    }

    pub fn native_stack_available(&self, frames: i64) -> bool {
        self.state.try_borrow().is_ok_and(|state| {
            frames >= 0 && state.source_frame_depth.saturating_add(frames as usize) <= state.recursion_limit as usize
        })
    }

    /// The directly exported module function is the native definition, and its
    /// stored self is the module. Method descriptors can instead allocate a
    /// fresh function wrapper on every lookup.
    pub(crate) fn builtin_function_module(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<Option<ObjectHandle>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::Function(function) = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError("expected function".into()));
        };
        if !function.builtin || function.builtin_bound_descriptor {
            return Ok(None);
        }
        let Some(Value::Object(receiver)) = &function.builtin_receiver else {
            return Ok(None);
        };
        let index = state.validate_handle(*receiver)?;
        Ok(matches!(
            state.slots[index].object.as_ref(),
            Some(Object::Module { .. })
        )
        .then_some(*receiver))
    }

    pub fn bind_builtin_receiver(
        &self,
        handle: ObjectHandle,
        receiver: Value,
    ) -> RuntimeResult<()> {
        self.store_builtin_receiver(handle, receiver, false)
    }

    pub(crate) fn bind_builtin_descriptor_receiver(
        &self,
        handle: ObjectHandle,
        receiver: Value,
    ) -> RuntimeResult<()> {
        self.store_builtin_receiver(handle, receiver, true)
    }

    fn store_builtin_receiver(
        &self,
        handle: ObjectHandle,
        receiver: Value,
        bound_descriptor: bool,
    ) -> RuntimeResult<()> {
        self.validate(&receiver)?;
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::Function(function) = state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected builtin function".into()));
        };
        if !function.builtin {
            return Err(RuntimeError::TypeError(
                "receiver setup requires a builtin function".into(),
            ));
        }
        function.builtin_receiver = Some(receiver);
        function.builtin_bound_descriptor = bound_descriptor;
        Ok(())
    }
    pub fn attach_function_code(
        &self,
        handle: ObjectHandle,
        code: ObjectHandle,
    ) -> RuntimeResult<()> {
        if self.kind(code)? != ObjectKind::Code {
            return Err(RuntimeError::TypeError(
                "function code must be a native code object".into(),
            ));
        }
        self.register_code_entry(handle,code)?;
        let (code_name,code_qualname)=self.code_name_values(code)?;
        let metadata=self.code_info(code)?;
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        match state.slots[index].object.as_mut().unwrap() {
            Object::Function(function) => {
                if function.native.metadata.name==metadata.name {function.name_value=code_name;}
                if function.native.metadata.qualname==metadata.qualname {function.qualname_value=code_qualname;}
                function.code = Some(code);
                Ok(())
            }
            _ => Err(RuntimeError::TypeError("expected function".into())),
        }
    }
    pub fn function_dictionary(&self, handle: ObjectHandle) -> RuntimeResult<ObjectHandle> {
        let _function = self.root(Value::Object(handle))?;
        let function = self.function_object(handle)?;
        if function.builtin {
            return Err(RuntimeError::AttributeMissing {
                object: handle,
                name: "__dict__".into(),
            });
        }
        self.ensure_function_dictionary(handle, function.dictionary)
    }

    pub(crate) fn store_native_method_text_signature(
        &self,
        handle: ObjectHandle,
        text: Option<String>,
    ) -> RuntimeResult<()> {
        let _function = self.root(Value::Object(handle))?;
        let function = self.function_object(handle)?;
        if !function.builtin {
            return Err(RuntimeError::TypeError("expected native builtin method".into()));
        }
        let dictionary = self.ensure_function_dictionary(handle, function.dictionary)?;
        self.dict_set(
            dictionary,
            Value::from("__text_signature__"),
            text.map(Value::from).unwrap_or(Value::None),
        )
    }

    fn ensure_function_dictionary(
        &self,
        handle: ObjectHandle,
        dictionary: Option<ObjectHandle>,
    ) -> RuntimeResult<ObjectHandle> {
        if let Some(dictionary) = dictionary {
            return Ok(dictionary);
        }
        let dictionary = self.dict()?;
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::Function(function) = state.slots[index].object.as_mut().unwrap() else {
            unreachable!()
        };
        function.dictionary = Some(dictionary);
        Ok(dictionary)
    }
    fn function_annotations(&self, handle: ObjectHandle) -> RuntimeResult<ObjectHandle> {
        let _function = self.root(Value::Object(handle))?;
        let function = self.function_object(handle)?;
        if let Some(annotations) = function.annotations {
            return Ok(annotations);
        }
        let annotations = if let Some(annotate) = function.annotate {
            let _depth = self.begin_annotation_evaluation()?;
            let mut facade = self.clone();
            let mut arguments = CallArgs::default();
            arguments.positional(Value::from(1));
            let evaluated = facade.call(annotate, arguments)?;
            let value = evaluated.get()?;
            let Some(handle) = value
                .object()
                .filter(|handle| self.kind(*handle) == Ok(ObjectKind::Dict))
            else {
                return Err(RuntimeError::TypeError(format!(
                    "__annotate__ returned non-dict of type '{}'",
                    self.type_metadata(self.type_of(&value)?)?.name
                )));
            };
            self.pin_values(&[Value::Object(handle)])?;
            handle
        } else {
            self.dict()?
        };
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::Function(function) = state.slots[index].object.as_mut().unwrap() else {
            unreachable!()
        };
        function.annotations = Some(annotations);
        Ok(annotations)
    }
    pub(crate) fn function_attribute(
        &self,
        handle: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<Option<Value>> {
        let function = self.function_object(handle)?;
        let value = match name {
            "__self__" if function.builtin && function.builtin_receiver.is_some() => {
                function.builtin_receiver
            }
            "__name__" => Some(function.name_value),
            "__qualname__" => Some(function.qualname_value),
            "__module__" => Some(function.module),
            "__doc__" => Some(function.doc),
            "__text_signature__" if function.builtin => Some(match function.dictionary {
                Some(dictionary) => self.dict_get(dictionary, &Value::from(name))?.unwrap_or(Value::None),
                None => Value::None,
            }),
            "__self__"
                if function.builtin
                    && function
                        .native
                        .environment
                        .is_some_and(|handle| self.kind(handle) == Ok(ObjectKind::Property)) =>
            {
                function.native.environment.map(Value::Object)
            }
            "__dict__" if !function.builtin => {
                Some(Value::Object(self.function_dictionary(handle)?))
            }
            "__annotations__" if !function.builtin => {
                Some(Value::Object(self.function_annotations(handle)?))
            }
            "__annotate__" if !function.builtin => {
                Some(function.annotate.map(Value::Object).unwrap_or(Value::None))
            }
            "__type_params__" if !function.builtin => {
                Some(Value::Object(self.function_type_parameters(handle)?))
            }
            "__defaults__" if !function.builtin => {
                Some(function.defaults.map(Value::Object).unwrap_or(Value::None))
            }
            "__kwdefaults__" if !function.builtin => Some(
                function
                    .keyword_defaults
                    .map(Value::Object)
                    .unwrap_or(Value::None),
            ),
            "__closure__" if !function.builtin => {
                Some(function.closure.map(Value::Object).unwrap_or(Value::None))
            }
            "__code__" if !function.builtin => Some(Value::Object(function.code.ok_or(
                RuntimeError::Unsupported("native callable has no source code metadata"),
            )?)),
            "__globals__" if !function.builtin && function.exposed_globals.is_some() => {
                function.exposed_globals.map(Value::Object)
            }
            "__globals__" if !function.builtin => match function.globals {
                Some(globals) => Some(Value::Object(self.module_dict(globals)?)),
                None => {
                    return Err(RuntimeError::Unsupported(
                        "native function has no Python globals namespace",
                    ));
                }
            },
            "__builtins__" if !function.builtin => Some(match function.builtins {
                Some(Value::Object(mapping)) if self.kind(mapping)? == ObjectKind::Module => {
                    Value::Object(self.module_dict(mapping)?)
                }
                Some(mapping) => mapping,
                None => Value::Object(self.builtins()?),
            }),
            "__class__" => Some(Value::Object(self.type_of(&Value::Object(handle))?)),
            _ => {
                let value = if let Some(dictionary) = function.dictionary {
                    self.dict_get(dictionary, &Value::from(name))?
                } else {
                    None
                };
                if value.is_none() && !function.builtin && name == "__get__" {
                    Some(self.function_get_descriptor_attribute(handle)?)
                } else {
                    value
                }
            }
        };
        self.pin_values(&value.clone().into_iter().collect::<Vec<_>>())?;
        Ok(value)
    }
    pub(crate) fn set_function_attribute(
        &self,
        handle: ObjectHandle,
        name: &str,
        value: Value,
    ) -> RuntimeResult<()> {
        self.validate(&value)?;
        let function = self.function_object(handle)?;
        if function.builtin && name != "__module__" {
            return Err(RuntimeError::AttributeMissing {
                object: handle,
                name: name.into(),
            });
        }
        match name {
            "__type_params__" => {
                if !value.object().is_some_and(|object| {
                    matches!(
                        self.kind(object),
                        Ok(ObjectKind::Tuple | ObjectKind::StatResult | ObjectKind::SysFlags | ObjectKind::TimeStruct)
                    )
                }) {
                    return Err(RuntimeError::TypeError(
                        "__type_params__ must be set to a tuple".into(),
                    ));
                }
            }
            "__annotate__" => {
                if !matches!(value, Value::None) {
                    let callable = match value.object() {
                        Some(handle) => match self.kind(handle)? {
                            ObjectKind::Function
                            | ObjectKind::BoundMethod
                            | ObjectKind::StaticMethod
                            | ObjectKind::MethodDescriptor
                            | ObjectKind::ClassMethodDescriptor
                            | ObjectKind::GenericAlias
                            | ObjectKind::ConstEvaluator
                            | ObjectKind::WeakReference
                            | ObjectKind::WrapperDescriptor
                            | ObjectKind::MethodWrapper
                            | ObjectKind::Type => true,
            ObjectKind::WeakProxy => self.weak_proxy_info(handle)?.callable,
                            ObjectKind::Instance | ObjectKind::Exception => self
                                .lookup_type_attr(self.instance_class(handle)?, "__call__")?
                                .is_some(),
                            _ => false,
                        },
                        None => false,
                    };
                    if !callable {
                        return Err(RuntimeError::TypeError(
                            "__annotate__ must be callable or None".into(),
                        ));
                    }
                }
            }
            "__code__" => {
                return Err(RuntimeError::Unsupported(
                    "replacing native AOT code objects is not supported yet",
                ));
            }
            "__globals__" | "__closure__" | "__builtins__" | "__class__" => {
                return Err(RuntimeError::AttributeMissing {
                    object: handle,
                    name: name.into(),
                });
            }
            "__name__" | "__qualname__" => {
                if !matches!(value, Value::Unicode(_)) {
                    return Err(RuntimeError::TypeError(format!(
                        "{name} must be set to a string object"
                    )));
                }
            }
            "__dict__" | "__annotations__" | "__kwdefaults__" => {
                let allowed = matches!(value, Value::None) && name != "__dict__"
                    || value
                        .object()
                        .is_some_and(|object| self.kind(object) == Ok(ObjectKind::Dict));
                if !allowed {
                    return Err(RuntimeError::TypeError(format!(
                        "{name} must be set to a dictionary{}",
                        if name == "__dict__" { "" } else { " or None" }
                    )));
                }
            }
            "__defaults__" => {
                if !matches!(value, Value::None)
                    && !value
                        .object()
                        .is_some_and(|object| matches!(self.kind(object), Ok(ObjectKind::Tuple | ObjectKind::StatResult | ObjectKind::SysFlags | ObjectKind::TimeStruct)))
                {
                    return Err(RuntimeError::TypeError(
                        "__defaults__ must be set to a tuple object".into(),
                    ));
                }
            }
            "__module__" | "__doc__" => {}
            _ => {
                let dictionary = self.function_dictionary(handle)?;
                return self.dict_set(dictionary, Value::from(name), value);
            }
        }
        if name=="__doc__" {self.remember_code_doc(handle,&value)?;}
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::Function(function) = state.slots[index].object.as_mut().unwrap() else {
            unreachable!()
        };
        match name {
            "__name__" => {
                function.name_value=value.clone();
                let Value::Unicode(name) = value else {
                    unreachable!()
                };
                function.native.metadata.name = name.to_string();
            }
            "__qualname__" => {
                function.qualname_value=value.clone();
                let Value::Unicode(name) = value else {
                    unreachable!()
                };
                function.native.metadata.qualname = name.to_string();
            }
            "__module__" => function.module = value,
            "__doc__" => function.doc = value,
            "__dict__" => function.dictionary = value.object(),
            "__type_params__" => function.type_parameters = value.object(),
            "__annotations__" => {
                function.annotations = value.object();
                function.annotate = None;
            }
            "__annotate__" => {
                function.annotate = value.object();
                if function.annotate.is_some() {
                    function.annotations = None;
                }
            }
            "__defaults__" => function.defaults = value.object(),
            "__kwdefaults__" => function.keyword_defaults = value.object(),
            _ => unreachable!(),
        }
        Ok(())
    }
    pub(super) fn bind_native_invocation(
        &self,
        handle: ObjectHandle,
        arguments: CallArgs,
    ) -> RuntimeResult<(NativeInvocation, crate::BoundCall)> {
        let (invocation, mut signature, defaults, keyword_defaults) = {
            let state = self
                .state
                .try_borrow()
                .map_err(|_| RuntimeError::BorrowConflict)?;
            let index = state.validate_handle(handle)?;
            let Object::Function(function) = state.slots[index].object.as_ref().unwrap() else {
                return Err(RuntimeError::TypeError("expected function".into()));
            };
            let invocation = NativeInvocation {
                code: function.native.code,
                environment: function.native.environment,
                builtins: function.builtins.clone(),
                annotation_context: function.annotation_context,
            };
            let signature = &function.native.metadata.signature;
            // The signature was validated at allocation. Supplying every
            // positional parameter leaves live defaults unused.
            if signature.varargs.is_none()
                && signature.varkw.is_none()
                && signature.parameters.len() == arguments.arguments.len()
                && signature.parameters.last().is_none_or(|p| p.kind != ParameterKind::KeywordOnly)
                && arguments.arguments.iter().all(|value| matches!(value, crate::Argument::Positional(_)))
            {
                let parameters = signature.parameters.iter().zip(arguments.arguments).map(|(parameter, argument)| {
                    let crate::Argument::Positional(value) = argument else { unreachable!() };
                    (parameter.name.clone(), value)
                }).collect();
                let bound = crate::BoundCall { parameters, ..Default::default() };
                state.record_request_profile(|profile| profile.exact_positional_binds += 1);
                return Ok((invocation, bound));
            }
            (
                invocation,
                signature.clone(),
                function.defaults,
                function.keyword_defaults,
            )
        };
        self.fill_live_defaults(&mut signature, defaults, keyword_defaults)?;
        match signature.bind(&arguments) {
            Ok(bound) => {
                self.record_request_profile(|profile| profile.binding_value_copies += bound.values().count() as u64);
                Ok((invocation, bound))
            }
            Err(error) => Err(self.python_function_binding_error(handle, &signature, &arguments, error)?),
        }
    }
    fn fill_live_defaults(
        &self,
        signature: &mut Signature,
        positional_defaults: Option<ObjectHandle>,
        keyword_defaults: Option<ObjectHandle>,
    ) -> RuntimeResult<()> {
        // allocate_function clears stored parameter defaults after moving them to slots.
        if positional_defaults.is_none() && keyword_defaults.is_none() {
            return Ok(());
        }
        let defaults = match positional_defaults {
            Some(defaults) => self.tuple_items(defaults)?,
            None => Vec::new(),
        };
        let count = signature
            .parameters
            .iter()
            .filter(|parameter| parameter.kind != ParameterKind::KeywordOnly)
            .count();
        let used = defaults.len().min(count);
        let start = count - used;
        let mut position = 0;
        for parameter in &mut signature.parameters {
            parameter.default = if parameter.kind == ParameterKind::KeywordOnly {
                match keyword_defaults {
                    Some(dictionary) => {
                        self.dict_get(dictionary, &Value::from(parameter.name.clone()))?
                    }
                    None => None,
                }
            } else {
                let default = if position >= start {
                    Some(defaults[defaults.len() - used + position - start].clone())
                } else {
                    None
                };
                position += 1;
                default
            };
        }
        Ok(())
    }
    pub(super) fn current_function_metadata(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<FunctionMetadata> {
        let function = self.function_object(handle)?;
        let mut native = function.native;
        self.fill_live_defaults(
            &mut native.metadata.signature,
            function.defaults,
            function.keyword_defaults,
        )?;
        if let Value::Unicode(module) = function.module {
            native.metadata.module = module.to_string();
        }
        if let Some(annotations) = function.annotations {
            native.metadata.annotations = self
                .dict_items(annotations)?
                .into_iter()
                .filter_map(|(name, value)| match name {
                    Value::Unicode(name) => Some((name.to_string(), value)),
                    _ => None,
                })
                .collect();
        }
        native.metadata.wrapped = match function.dictionary {
            Some(dictionary) => self
                .dict_get(dictionary, &Value::from("__wrapped__"))?
                .and_then(|value| value.object()),
            None => None,
        };
        let values = native.edges();
        self.pin_values(&values)?;
        Ok(native.metadata)
    }
}
