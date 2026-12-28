//! Actual annotationlib.ForwardRef values. Native name lookup is supported;
//! arbitrary runtime expression compilation/evaluation is deliberately absent.
use crate::*;

// CPython 3.14.8 annotationlib._SLOTS, in the original declaration order.
const FORWARD_REF_SLOTS: [&str; 13] = [
    "__forward_is_argument__",
    "__forward_is_class__",
    "__forward_module__",
    "__weakref__",
    "__arg__",
    "__globals__",
    "__extra_names__",
    "__code__",
    "__ast_node__",
    "__cell__",
    "__owner__",
    "__stringifier_dict__",
    "__resolved_str_cache__",
];

#[derive(Clone, Debug)]
pub struct NativeForwardRefInfo {
    pub class: ObjectHandle,
    pub argument: String,
    pub module: Value,
    pub owner: Value,
    pub is_argument: Value,
    pub is_class: Value,
    pub globals: Option<ObjectHandle>,
    pub extra_names: Option<ObjectHandle>,
    pub cell: Option<ObjectHandle>,
    pub name_only: bool,
    pub code: Option<Value>,
    pub ast_node: Option<Value>,
    pub resolved_cache: Option<Value>,
    pub stringifier_dict: Option<Value>,
    pub(crate) symbolic_expression: Option<crate::annotation_symbols::AnnotationExpression>,
}
impl NativeForwardRefInfo {
    pub(crate) fn edges(&self) -> Vec<Value> {
        [
            Value::Object(self.class),
            self.module.clone(),
            self.owner.clone(),
            self.is_argument.clone(),
            self.is_class.clone(),
        ]
        .into_iter()
        .chain(
            [self.globals, self.extra_names, self.cell]
                .into_iter()
                .flatten()
                .map(Value::Object),
        )
        .chain(
            [
                self.code.clone(),
                self.ast_node.clone(),
                self.resolved_cache.clone(),
                self.stringifier_dict.clone(),
            ]
            .into_iter()
            .flatten(),
        )
        .chain(
            self.symbolic_expression
                .iter()
                .flat_map(crate::annotation_symbols::AnnotationExpression::edges),
        )
        .collect()
    }
}
#[derive(Clone, Debug)]
pub struct ForwardRefEvaluation {
    pub globals: Option<ObjectHandle>,
    pub locals: Option<ObjectHandle>,
    pub type_params: Option<ObjectHandle>,
    pub owner: Option<Value>,
    pub format: Value,
}
impl Default for ForwardRefEvaluation {
    fn default() -> Self {
        Self {
            globals: None,
            locals: None,
            type_params: None,
            owner: None,
            format: Value::from(1),
        }
    }
}
pub(crate) fn is_name(name: &str) -> bool {
    crate::slots::valid_identifier(name)
        && !matches!(
            name,
            "False"
                | "None"
                | "True"
                | "and"
                | "as"
                | "assert"
                | "async"
                | "await"
                | "break"
                | "class"
                | "continue"
                | "def"
                | "del"
                | "elif"
                | "else"
                | "except"
                | "finally"
                | "for"
                | "from"
                | "global"
                | "if"
                | "import"
                | "in"
                | "is"
                | "lambda"
                | "nonlocal"
                | "not"
                | "or"
                | "pass"
                | "raise"
                | "return"
                | "try"
                | "while"
                | "with"
                | "yield"
        )
}
impl Heap {
    /// Used only by the exact pinned typing helper's discarded property read.
    /// The original call needs a syntax check, and never consumes a code object.
    pub fn source_validate_typing_forward_ref(&mut self, reference: Value) -> RuntimeResult<()> {
        let _reference = self.root(reference.clone())?;
        let property = "__forward_code__";
        let Some(handle) = reference
            .object()
            .filter(|handle| self.kind(*handle) == Ok(ObjectKind::ForwardRef))
        else {
            self.get_attribute(reference, property)?;
            return Ok(());
        };
        let class = self.instance_class(handle)?;
        if self.lookup_type_attr(class, property)?.is_some()
            || self.get_attr(class, "__getattribute__")?.is_some()
        {
            self.get_attribute(reference, property)?;
            return Ok(());
        }
        if self.get_attribute(reference.clone(), "__code__")?.get()? != Value::None {
            return Ok(());
        }
        let argument = self.forward_ref_info(handle)?.argument;
        use crate::native_tokenize::TypingExpressionError;
        match crate::native_tokenize::validate_typing_expression(&argument) {
            Ok(()) => Ok(()),
            Err(TypingExpressionError::Unsupported) => Err(RuntimeError::Unsupported(
                "ForwardRef expression is outside native typing syntax validation",
            )),
            Err(TypingExpressionError::Limit) => Err(RuntimeError::Unsupported(
                "ForwardRef expression exceeds native typing syntax validation limits",
            )),
            Err(TypingExpressionError::Malformed) => {
                let argument = crate::representation_value(self, &Value::from(argument))?;
                let message = Value::from(format!(
                    "Forward reference must be an expression -- got {argument}"
                ));
                let exception =
                    self.builtin_exception(BuiltinType::SyntaxError, vec![message.clone()], None)?;
                let _exception = self.root(Value::Object(exception))?;
                self.set_attr(exception, "msg", message)?;
                for name in [
                    "filename",
                    "lineno",
                    "offset",
                    "text",
                    "end_lineno",
                    "end_offset",
                    "print_file_and_line",
                ] {
                    self.set_attr(exception, name, Value::None)?;
                }
                Err(self.raise(exception)?)
            }
        }
    }

    pub fn finalize_annotation_context(
        &self,
        context: ObjectHandle,
        cell_dict: Option<ObjectHandle>,
    ) -> RuntimeResult<()> {
        let _context = self.root(Value::Object(context))?;
        let spec = self.annotation_context_info(context)?;
        if spec.mode != AnnotationMode::ForwardRef {
            return Err(RuntimeError::Unsupported(
                "only ForwardRef annotation contexts may transmogrify symbols",
            ));
        }
        let class = self.annotation_forward_ref_type()?;
        let globals = match spec.origin_globals {
            Some(origin) if self.kind(origin)? == ObjectKind::Module => {
                Some(self.module_dict(origin)?)
            }
            Some(origin) if self.kind(origin)? == ObjectKind::Dict => Some(origin),
            Some(_) => {
                return Err(RuntimeError::TypeError(
                    "annotation origin globals require module or dict".into(),
                ));
            }
            None => None,
        };
        for symbol in self.annotation_context_symbols(context)? {
            if self.kind(symbol)? != ObjectKind::AnnotationSymbol {
                continue;
            }
            let old = self.annotation_symbol_info(symbol)?;
            let (argument, extra_names) = if let Some(expression) = &old.expression {
                (
                    expression.render(&mut self.clone(), false)?,
                    expression.extra_names(self)?,
                )
            } else {
                (old.name, None)
            };
            let _captures = extra_names
                .map(|names| self.root(Value::Object(names)))
                .transpose()?;
            self.convert_annotation_symbol(
                symbol,
                NativeForwardRefInfo {
                    class,
                    argument,
                    module: Value::None,
                    owner: spec.owner.clone(),
                    is_argument: Value::Bool(false),
                    is_class: Value::Bool(
                        spec.owner
                            .object()
                            .is_some_and(|owner| self.kind(owner) == Ok(ObjectKind::Type)),
                    ),
                    globals,
                    extra_names,
                    cell: old.cell.or(cell_dict),
                    name_only: old.expression.is_none(),
                    code: Some(Value::None),
                    ast_node: Some(Value::None),
                    resolved_cache: Some(Value::None),
                    stringifier_dict: Some(Value::None),
                    symbolic_expression: old.expression,
                },
            )?;
        }
        Ok(())
    }
    pub fn annotation_forward_ref_type(&self) -> RuntimeResult<ObjectHandle> {
        if let Some(class) = self.cached_native_class("annotationlib.ForwardRef")? {
            return Ok(class);
        }
        let class = self.type_object(TypeMetadata {
            name: "ForwardRef".into(),
            module: "annotationlib".into(),
            bases: vec![self.builtin_type(BuiltinType::Object)?],
        })?;
        let _class = self.root(Value::Object(class))?;
        self.set_metaclass(class, Some(self.builtin_type(BuiltinType::Type)?))?;
        self.install_forward_ref_slots(class)?;
        for (name, code) in [
            ("__new__", construct as NativeCode),
            ("evaluate", evaluate),
            ("__repr__", repr),
            ("__eq__", equal),
            ("__hash__", forward_ref_hash),
            ("__init_subclass__", subclass_unavailable),
            ("__or__", union_forward),
            ("__ror__", union_reflected),
        ] {
            let signature = match name {
                "__new__" => Signature {
                    parameters: vec![
                        Parameter::required("cls", ParameterKind::PositionalOnly),
                        Parameter::required("arg", ParameterKind::PositionalOrKeyword),
                        Parameter::defaulted("module", ParameterKind::KeywordOnly, Value::None),
                        Parameter::defaulted("owner", ParameterKind::KeywordOnly, Value::None),
                        Parameter::defaulted(
                            "is_argument",
                            ParameterKind::KeywordOnly,
                            Value::Bool(true),
                        ),
                        Parameter::defaulted(
                            "is_class",
                            ParameterKind::KeywordOnly,
                            Value::Bool(false),
                        ),
                    ],
                    ..Default::default()
                },
                "evaluate" => Signature {
                    parameters: vec![
                        Parameter::required("self", ParameterKind::PositionalOrKeyword),
                        Parameter::defaulted("globals", ParameterKind::KeywordOnly, Value::None),
                        Parameter::defaulted("locals", ParameterKind::KeywordOnly, Value::None),
                        Parameter::defaulted(
                            "type_params",
                            ParameterKind::KeywordOnly,
                            Value::None,
                        ),
                        Parameter::defaulted("owner", ParameterKind::KeywordOnly, Value::None),
                        Parameter::defaulted(
                            "format",
                            ParameterKind::KeywordOnly,
                            Value::Object(self.annotation_format(1)?),
                        ),
                    ],
                    ..Default::default()
                },
                _ => Signature {
                    varargs: Some("args".into()),
                    varkw: Some("kwargs".into()),
                    ..Default::default()
                },
            };
            let function = self.function(NativeFunction {
                code,
                environment: None,
                metadata: FunctionMetadata {
                    name: name.into(),
                    qualname: format!("ForwardRef.{name}"),
                    module: "annotationlib".into(),
                    signature,
                    ..Default::default()
                },
            })?;
            self.set_attr(class, name, Value::Object(function))?;
        }
        self.cache_native_class("annotationlib.ForwardRef", class)?;
        Ok(class)
    }

    fn install_forward_ref_slots(&self, class: ObjectHandle) -> RuntimeResult<()> {
        let mut layout = self.type_slot_layout(class)?;
        layout.weakrefs = true;
        layout.dictionary = false;
        self.store_type_slot_layout(class, layout)?;
        let slots = self.tuple(FORWARD_REF_SLOTS.into_iter().map(Value::from).collect())?;
        self.set_attr(class, "__slots__", Value::Object(slots))?;
        for name in FORWARD_REF_SLOTS {
            let descriptor = if name == "__weakref__" {
                self.getset_descriptor(class, name, None, Some(forward_ref_weakref), None)?
            } else {
                self.allocate_member_descriptor(crate::member_descriptors::MemberDescriptorInfo {
                    owner: class,
                    name: name.into(),
                    name_value: Value::from(name),
                    storage: crate::member_descriptors::MemberStorage::ForwardRefSlot,
                    qualname: None,
                })?
            };
            self.set_attr(class, name, Value::Object(descriptor))?;
        }
        Ok(())
    }

    pub fn forward_ref(
        &self,
        argument: Value,
        module: Value,
        owner: Value,
        is_argument: Value,
        is_class: Value,
    ) -> RuntimeResult<ObjectHandle> {
        let Value::Unicode(argument) = argument else {
            return Err(RuntimeError::TypeError(format!(
                "Forward reference must be a string -- got {}",
                crate::representation_value(self, &argument)?
            )));
        };
        let argument = argument.to_string();
        let class = self.annotation_forward_ref_type()?;
        self.allocate_forward_ref(NativeForwardRefInfo {
            class,
            name_only: is_name(&argument),
            argument,
            module,
            owner,
            is_argument,
            is_class,
            globals: None,
            extra_names: None,
            cell: None,
            code: Some(Value::None),
            ast_node: Some(Value::None),
            resolved_cache: Some(Value::None),
            stringifier_dict: None,
            symbolic_expression: None,
        })
    }
    pub fn forward_ref_evaluate(
        &self,
        handle: ObjectHandle,
        options: ForwardRefEvaluation,
    ) -> RuntimeResult<Value> {
        let _owner = self.root(Value::Object(handle))?;
        let info = self.forward_ref_info(handle)?;
        let mut roots = info
            .edges()
            .into_iter()
            .map(|v| self.root(v))
            .collect::<RuntimeResult<Vec<_>>>()?;
        roots.push(self.root(options.format.clone())?);
        for value in [options.globals, options.locals, options.type_params]
            .into_iter()
            .flatten()
        {
            roots.push(self.root(Value::Object(value))?);
        }
        if let Some(value) = &options.owner {
            roots.push(self.root(value.clone())?);
        }
        let format = |n| {
            crate::compare_values(
                self,
                options.format.clone(),
                Value::Object(self.annotation_format(n)?),
                Comparison::Equal,
            )
            .and_then(|v| crate::truthy(self, &v))
        };
        if format(4)? {
            return self.forward_ref_resolved(handle);
        }
        let value_format = format(1)?;
        let forward = if value_format { false } else { format(3)? };
        if !forward && !value_format {
            let error = self.builtin_exception(
                BuiltinType::NotImplementedError,
                vec![options.format],
                None,
            )?;
            return Err(self.raise(error)?);
        }
        let info = self.forward_ref_info(handle)?;
        if let Some(cell) = info.cell {
            if self.kind(cell)? == ObjectKind::Cell {
                if let Some(value) = self.cell_get(cell)? {
                    return Ok(value);
                }
            }
        }
        let owner = options
            .owner
            .filter(|v| !matches!(v, Value::None))
            .unwrap_or(info.owner.clone());
        let mut globals = options.globals;
        if globals.is_none() && !matches!(info.module, Value::None) {
            globals = self.forward_ref_module_dictionary(&info.module, false)?;
        }
        if globals.is_none() {
            globals = info.globals;
        }
        if globals.is_none() {
            globals = match owner.object() {
                Some(owner) if self.kind(owner)? == ObjectKind::Module => {
                    Some(self.module_dict(owner)?)
                }
                Some(owner) if self.kind(owner)? == ObjectKind::Type => {
                    match self.optional_forward_attribute(Value::Object(owner), "__module__")? {
                        Some(name) if crate::truthy(self, &name)? => {
                            self.forward_ref_module_dictionary(&name, true)?
                        }
                        _ => None,
                    }
                }
                Some(owner) if self.annotation_callable(&Value::Object(owner))? => self
                    .optional_forward_attribute(Value::Object(owner), "__globals__")?
                    .and_then(|v| v.object()),
                _ => None,
            };
        }
        let globals = match globals {
            Some(h) if self.kind(h)? == ObjectKind::Dict => h,
            Some(_) => {
                return Err(RuntimeError::Unsupported(
                    "ForwardRef globals currently require an actual dictionary",
                ));
            }
            None => self.dict()?,
        };
        roots.push(self.root(Value::Object(globals))?);
        let type_params = match options.type_params {
            Some(value) => Some(value),
            None if !matches!(owner, Value::None) => self
                .optional_forward_attribute(owner.clone(), "__type_params__")?
                .and_then(|v| v.object()),
            None => None,
        };
        if let Some(params) = type_params {
            roots.push(self.root(Value::Object(params))?);
        }
        let cells = info.cell.filter(|h| self.kind(*h) == Ok(ObjectKind::Dict));
        let extra_names_are_present = || match info.extra_names {
            Some(names) => crate::truthy(self, &Value::Object(names)),
            None => Ok(false),
        };
        let locals = match options.locals {
            // Only the injected annotations context needs a private dictionary.
            // Ordinary lookup must still use the supplied live mapping.
            Some(original)
                if type_params.is_some() || cells.is_some() || extra_names_are_present()? =>
            {
                let locals = self.dict()?;
                roots.push(self.root(Value::Object(locals))?);
                self.dictionary_update_into(locals, Value::Object(original))?;
                locals
            }
            Some(original) => original,
            None => {
                let locals = self.dict()?;
                roots.push(self.root(Value::Object(locals))?);
                if let Some(owner) =
                    owner.object().filter(|h| self.kind(*h) == Ok(ObjectKind::Type))
                {
                    self.dictionary_update_into(
                        locals,
                        Value::Object(self.type_dictionary(owner)?),
                    )?;
                }
                locals
            }
        };
        if let Some(params) = type_params {
            let iterator = crate::get_iterator(self, Value::Object(params))?;
            while let Some(param) = crate::iterator_next(self, &iterator.get()?)? {
                let param = param.get()?;
                let name = self
                    .optional_forward_attribute(param.clone(), "__name__")?
                    .ok_or(RuntimeError::Unsupported(
                        "type parameter requires __name__",
                    ))?;
                if self.dict_get(locals, &name)?.is_none() {
                    self.dict_set(locals, name, param)?;
                }
            }
        }
        if let Some(cells) = cells {
            for (name, cell) in self.dict_items(cells)? {
                let cell = cell.object().ok_or_else(|| {
                    RuntimeError::TypeError("ForwardRef cell dictionary requires cells".into())
                })?;
                if let Some(value) = self.cell_get(cell)? {
                    if self.dict_get(locals, &name)?.is_none() {
                        self.dict_set(locals, name, value)?;
                    }
                }
            }
        }
        if let Some(extra) = info.extra_names {
            if extra_names_are_present()? {
                self.dictionary_update_into(locals, Value::Object(extra))?;
            }
        }
        if let Some(expression) = &info.symbolic_expression {
            match expression.evaluate(self, locals, globals) {
                Err(error) if forward && self.error_matches(&error, BuiltinType::Exception)? => {
                    if let RuntimeError::Raised(exception) = error {
                        self.clear_exception(exception)?;
                    }
                    return Ok(Value::Object(handle));
                }
                result => return result,
            }
        }
        if !info.name_only {
            return Err(RuntimeError::Unsupported(
                "compound or dynamically compiled ForwardRef evaluation requires a native expression evaluator and is not implemented",
            ));
        }
        let key = Value::from(info.argument.clone());
        for namespace in [locals, globals] {
            let namespace = Value::Object(namespace);
            if crate::contains_value(self, &namespace, &key)? {
                return crate::get_item(self, namespace, key);
            }
        }
        if let Some(value) = self.dict_get(self.builtins()?, &key)? {
            return Ok(value);
        }
        if forward {
            return Ok(Value::Object(handle));
        }
        let error = self.builtin_exception(
            BuiltinType::NameError,
            vec![Value::from(format!(
                "name '{}' is not defined",
                info.argument
            ))],
            None,
        )?;
        self.set_attr(error, "name", key)?;
        Err(self.raise(error)?)
    }
    fn forward_ref_module_dictionary(
        &self,
        name: &Value,
        require_truthy: bool,
    ) -> RuntimeResult<Option<ObjectHandle>> {
        let Some(value) = self.dict_get(self.modules_dict()?, name)? else {
            return Ok(None);
        };
        let _module = self.root(value.clone())?;
        if require_truthy && !crate::truthy(self, &value)? {
            return Ok(None);
        }
        let Some(module) = value.object() else {
            return Ok(None);
        };
        if self.kind(module)? == ObjectKind::Module {
            Ok(Some(self.module_dict(module)?))
        } else {
            Ok(self
                .optional_forward_attribute(Value::Object(module), "__dict__")?
                .and_then(|v| v.object()))
        }
    }
    fn optional_forward_attribute(&self, value: Value, name: &str) -> RuntimeResult<Option<Value>> {
        let mut heap = self.clone();
        match heap.get_attribute(value, name) {
            Ok(value) => Ok(Some(value.get()?)),
            Err(error) if self.error_matches(&error, BuiltinType::AttributeError)? => {
                if let RuntimeError::Raised(exception) = error {
                    self.clear_exception(exception)?;
                }
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }
    pub(crate) fn forward_ref_attribute(
        &mut self,
        handle: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let class = self.instance_class(handle)?;
        let value = match name {
            "__class__" => Some(Value::Object(class)),
            "__forward_arg__" => Some(self.forward_ref_member_value(handle, "__arg__")?),
            "__resolved_str__" => Some(self.forward_ref_resolved(handle)?),
            "__forward_code__" => {
                if let Some(override_value) = self.lookup_type_attr(class, name)? {
                    return self.descriptor_get(override_value, Some(Value::Object(handle)), class);
                }
                let code = self.forward_ref_member_value(handle, "__code__")?;
                if code == Value::None {
                    return Err(RuntimeError::Unsupported(
                        "ForwardRef Python code objects are not generated by the native compiler",
                    ));
                }
                Some(code)
            }
            _ => None,
        };
        if let Some(value) = value {
            return self.root(value);
        }
        if let Some(value) = self.lookup_type_attr(class, name)? {
            return self.descriptor_get(value, Some(Value::Object(handle)), class);
        }
        Err(RuntimeError::AttributeMissing {
            object: handle,
            name: name.into(),
        })
    }
    fn forward_ref_resolved(&self, handle: ObjectHandle) -> RuntimeResult<Value> {
        let info = self.forward_ref_info(handle)?;
        let cache = info
            .resolved_cache
            .ok_or_else(|| RuntimeError::AttributeMissing {
                object: handle,
                name: "__resolved_str_cache__".into(),
            })?;
        if cache != Value::None {
            return Ok(cache);
        }
        if let Some(expression) = &info.symbolic_expression {
            let resolved = Value::from(expression.render(&mut self.clone(), true)?);
            self.store_forward_ref_resolved(handle, resolved.clone())?;
            return Ok(resolved);
        }
        if let Some(extra) = info.extra_names {
            if !self.dict_items(extra)?.is_empty() {
                return Err(RuntimeError::Unsupported(
                    "ForwardRef extra-name expression rendering is not implemented",
                ));
            }
        }
        let resolved = Value::from(info.argument);
        self.store_forward_ref_resolved(handle, resolved.clone())?;
        Ok(resolved)
    }
}

fn forward_ref_weakref(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let receiver = heap
        .native_method_receiver(env)?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("expected ForwardRef instance".into()))?;
    heap.instance_weakref_attribute(receiver)
}

fn construct(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let class = call
        .get("cls")
        .and_then(Value::object)
        .expect("bound class");
    if class != heap.annotation_forward_ref_type()? {
        return Err(RuntimeError::TypeError("Cannot subclass ForwardRef".into()));
    }
    Ok(Value::Object(heap.forward_ref(
        call.get("arg").expect("arg").clone(),
        call.get("module").expect("module").clone(),
        call.get("owner").expect("owner").clone(),
        call.get("is_argument").expect("is_argument").clone(),
        call.get("is_class").expect("is_class").clone(),
    )?))
}
fn evaluate(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let handle = call
        .get("self")
        .and_then(Value::object)
        .ok_or_else(|| RuntimeError::TypeError("evaluate requires ForwardRef".into()))?;
    for name in ["globals", "locals", "type_params"] {
        let value = call.get(name).expect("bound option");
        if !matches!(value, Value::None) && value.object().is_none() {
            return Err(RuntimeError::Unsupported(
                "ForwardRef namespace and type parameter arguments currently require native container objects",
            ));
        }
    }
    let optional = |name| call.get(name).and_then(Value::object);
    heap.forward_ref_evaluate(
        handle,
        ForwardRefEvaluation {
            globals: optional("globals"),
            locals: optional("locals"),
            type_params: optional("type_params"),
            owner: call
                .get("owner")
                .filter(|v| !matches!(v, Value::None))
                .cloned(),
            format: call.get("format").expect("format").clone(),
        },
    )
}
fn repr(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let handle = call
        .varargs
        .first()
        .and_then(Value::object)
        .ok_or_else(|| RuntimeError::TypeError("repr requires ForwardRef".into()))?;
    let info = heap.forward_ref_info(handle)?;
    let mut extra = String::new();
    if !matches!(info.module, Value::None) {
        extra.push_str(&format!(
            ", module={}",
            crate::representation_value(heap, &info.module)?
        ));
    }
    if crate::truthy(heap, &info.is_class)? {
        extra.push_str(", is_class=True");
    }
    if !matches!(info.owner, Value::None) {
        extra.push_str(&format!(
            ", owner={}",
            crate::representation_value(heap, &info.owner)?
        ));
    }
    let resolved = heap.forward_ref_resolved(handle)?;
    Ok(Value::from(format!(
        "ForwardRef({}{extra})",
        crate::representation_value(heap, &resolved)?
    )))
}
fn equal(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let [left, right] = call.varargs.as_slice() else {
        return Err(RuntimeError::TypeError(
            "__eq__ requires two arguments".into(),
        ));
    };
    let Some(right) = right
        .object()
        .filter(|h| heap.kind(*h) == Ok(ObjectKind::ForwardRef))
    else {
        return Ok(Value::NotImplemented);
    };
    let left = heap.forward_ref_info(
        left.object()
            .ok_or_else(|| RuntimeError::TypeError("__eq__ requires ForwardRef".into()))?,
    )?;
    let right = heap.forward_ref_info(right)?;
    let same_cells = match (left.cell, right.cell) {
        (Some(a), Some(b))
            if heap.kind(a)? == ObjectKind::Dict && heap.kind(b)? == ObjectKind::Dict =>
        {
            let a = heap.dict_items(a)?;
            let b_items = heap.dict_items(b)?;
            let mut same = a.len() == b_items.len();
            if same {
                for (key, value) in a {
                    if heap.dict_get(b, &key)? != Some(value) {
                        same = false;
                        break;
                    }
                }
            }
            same
        }
        (a, b) => a == b,
    };
    if left.argument != right.argument || left.globals != right.globals || !same_cells {
        return Ok(Value::Bool(false));
    }
    for (a, b) in [
        (left.module, right.module),
        (left.is_class, right.is_class),
        (left.owner, right.owner),
        (
            normalized_extra(heap, left.extra_names)?,
            normalized_extra(heap, right.extra_names)?,
        ),
    ] {
        if !crate::truthy(heap, &crate::compare_values(heap, a, b, Comparison::Equal)?)? {
            return Ok(Value::Bool(false));
        }
    }
    Ok(Value::Bool(true))
}
fn normalized_extra(heap: &Heap, dictionary: Option<ObjectHandle>) -> RuntimeResult<Value> {
    Ok(match dictionary {
        Some(dictionary) if !heap.dict_items(dictionary)?.is_empty() => Value::Object(dictionary),
        _ => Value::None,
    })
}
fn forward_ref_hash(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let [reference] = call.varargs.as_slice() else {
        return Err(RuntimeError::TypeError("ForwardRef.__hash__ requires one argument".into()));
    };
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError("ForwardRef.__hash__ takes no keyword arguments".into()));
    }
    let reference = reference.object().ok_or_else(|| RuntimeError::TypeError("expected ForwardRef".into()))?;
    let _reference = heap.root(Value::Object(reference))?;
    let info = heap.forward_ref_info(reference)?;
    let globals_id = ref_hash_identity(heap, info.globals)?;
    let cells = match info.cell {
        Some(handle) if heap.kind(handle)? == ObjectKind::Dict => hash_ref_mapping(heap, handle, true)?,
        handle => heap.root(ref_hash_identity(heap, handle)?)?,
    };
    let extra = match info.extra_names {
        Some(handle) if !heap.dict_items(handle)?.is_empty() => hash_ref_mapping(heap, handle, false)?,
        _ => heap.root(Value::None)?,
    };
    let parts = heap.tuple(vec![
        Value::from(info.argument), info.module, globals_id, info.is_class,
        cells.get()?, info.owner, extra.get()?,
    ])?;
    crate::native_hash::native_hash_value(heap, Value::Object(parts)).map(Value::from)
}

fn ref_hash_identity(heap: &Heap, object: Option<ObjectHandle>) -> RuntimeResult<Value> {
    crate::builtins::native_id_value(heap, &object.map_or(Value::None, Value::Object))
}

fn hash_ref_mapping(heap: &Heap, dictionary: ObjectHandle, identity_values: bool) -> RuntimeResult<RootGuard> {
    let mut entries = heap.dict_items(dictionary)?.into_iter().map(|(key, value)| {
        let Value::Unicode(key) = key else {
            return Err(RuntimeError::Unsupported("ForwardRef mapping hashing requires string keys"));
        };
        let value = if identity_values { crate::builtins::native_id_value(heap, &value)? } else { value };
        Ok((key, value))
    }).collect::<RuntimeResult<Vec<_>>>()?;
    entries.sort_by(|(left, _), (right, _)| left.cmp(right));
    let pairs = entries.into_iter().map(|(key, value)| {
        heap.root(Value::Object(heap.tuple(vec![Value::Unicode(key), value])?))
    }).collect::<RuntimeResult<Vec<_>>>()?;
    let pairs = pairs.iter().map(RootGuard::get).collect::<RuntimeResult<Vec<_>>>()?;
    heap.root(Value::Object(heap.tuple(pairs)?))
}
fn union_forward(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if call.varargs.len() != 2 {
        return Err(RuntimeError::TypeError(
            "ForwardRef union requires two arguments".into(),
        ));
    }
    heap.union_from_values(call.varargs, true)
}
fn union_reflected(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if call.varargs.len() != 2 {
        return Err(RuntimeError::TypeError(
            "ForwardRef union requires two arguments".into(),
        ));
    }
    heap.union_from_values(vec![call.varargs[1].clone(), call.varargs[0].clone()], true)
}
fn subclass_unavailable(
    _: &mut Heap,
    _: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    Err(RuntimeError::TypeError("Cannot subclass ForwardRef".into()))
}
