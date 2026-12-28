//! Native annotationlib source ports over real AOT functions and heap objects.
//! No Python source, bytecode or runtime expression evaluator is executed here.
use crate::*;
#[derive(Clone, Debug)]
pub struct GetAnnotationsOptions {
    pub globals: Option<ObjectHandle>,
    pub locals: Option<ObjectHandle>,
    pub eval_str: bool,
    pub format: Value,
}
impl Default for GetAnnotationsOptions {
    fn default() -> Self {
        Self {
            globals: None,
            locals: None,
            eval_str: false,
            format: Value::from(1),
        }
    }
}
impl Heap {
    fn annotation_format_is(&self, value: &Value, expected: i64) -> RuntimeResult<bool> {
        crate::truthy(
            self,
            &crate::compare_values(
                self,
                value.clone(),
                Value::Object(self.annotation_format(expected)?),
                Comparison::Equal,
            )?,
        )
    }
    fn annotation_suppress(&self, error: RuntimeError) -> RuntimeResult<()> {
        if let RuntimeError::Raised(exception) = error {
            self.clear_exception(exception)?;
        }
        Ok(())
    }
    fn annotation_optional(&mut self, value: Value, name: &str) -> RuntimeResult<Option<Value>> {
        match self.get_attribute(value, name) {
            Ok(v) => Ok(Some(v.get()?)),
            Err(error) if self.error_matches(&error, BuiltinType::AttributeError)? => {
                self.annotation_suppress(error)?;
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }
    fn annotation_call(
        &mut self,
        annotate: ObjectHandle,
        format: Value,
    ) -> RuntimeResult<RootGuard> {
        self.call(
            annotate,
            CallArgs {
                arguments: vec![Argument::Positional(format)],
            },
        )
    }
    fn annotation_fake_context(
        &mut self,
        annotate: ObjectHandle,
        owner: Value,
        mode: AnnotationMode,
        allow_evaluation: bool,
    ) -> RuntimeResult<(ObjectHandle, Option<ObjectHandle>)> {
        if self.kind(annotate)? != ObjectKind::Function || self.function_is_builtin(annotate)? {
            return Err(RuntimeError::Unsupported(
                "fake annotation execution requires an actual native source function",
            ));
        }
        let primary = Value::Object(annotate);
        let _primary = self.root(primary.clone())?;
        let globals = self
            .get_attribute(primary.clone(), "__globals__")?
            .get()?
            .object()
            .ok_or(RuntimeError::Unsupported(
                "annotation source globals must be an actual dict",
            ))?;
        let builtins = self
            .get_attribute(primary.clone(), "__builtins__")?
            .get()?
            .object()
            .ok_or(RuntimeError::Unsupported(
                "annotation source builtins must be an actual dict",
            ))?;
        let lookup = self.dict()?;
        let _lookup = self.root(Value::Object(lookup))?;
        if allow_evaluation {
            for namespace in [builtins, globals] {
                for (key, value) in self.dict_items(namespace)? {
                    self.dict_set(lookup, key, value)?;
                }
            }
        }
        let closure = self
            .get_attribute(primary.clone(), "__closure__")?
            .get()?
            .object();
        let captured = self
            .dict_get(lookup, &Value::from("__builtins__"))?
            .unwrap_or(Value::Object(self.builtins()?));
        let context = self.annotation_context(AnnotationContextSpec {
            mode,
            allow_evaluation,
            owner,
            lookup_dict: lookup,
            origin_globals: Some(globals),
            captured_builtins: captured,
            original_closure: closure,
            fake_closure: None,
            override_locals: None,
            type_params: None,
            extra_names: None,
        })?;
        let _context = self.root(Value::Object(context))?;
        let Some(closure) = closure else {
            return Ok((context, None));
        };
        let cells = self.tuple_items(closure)?;
        if cells.is_empty() {
            return Ok((context, None));
        }
        let code = self
            .get_attribute(primary, "__code__")?
            .get()?
            .object()
            .ok_or(RuntimeError::Unsupported(
                "annotation source has no actual native code metadata",
            ))?;
        let freevars = self.code_info(code)?.freevars;
        if cells.len() != freevars.len() {
            return Err(RuntimeError::ValueError(
                "annotation closure and source freevars have different lengths".into(),
            ));
        }
        let mapping = self.dict()?;
        let _mapping = self.root(Value::Object(mapping))?;
        let mut fake = Vec::new();
        let mut roots = Vec::new();
        for (name, cell) in freevars.into_iter().zip(cells) {
            let cell = cell.object().ok_or(RuntimeError::Unsupported(
                "annotation source closure requires actual cell objects",
            ))?;
            self.dict_set(mapping, Value::from(name.clone()), Value::Object(cell))?;
            let fake_cell = if allow_evaluation && self.cell_get(cell)?.is_some() {
                cell
            } else {
                let symbol = self.annotation_symbol(context, &name, Some(cell))?;
                self.cell(Some(Value::Object(symbol)))?
            };
            roots.push(self.root(Value::Object(fake_cell))?);
            fake.push(Value::Object(fake_cell));
        }
        let tuple = self.tuple(fake)?;
        self.annotation_set_fake_closure(context, Some(tuple))?;
        Ok((context, Some(mapping)))
    }
    pub fn call_annotate_function(
        &mut self,
        annotate: ObjectHandle,
        format: Value,
        owner: Value,
        is_evaluate: bool,
    ) -> RuntimeResult<RootGuard> {
        let _roots = [
            self.root(Value::Object(annotate))?,
            self.root(format.clone())?,
            self.root(owner.clone())?,
        ];
        if self.annotation_format_is(&format, 2)? {
            return Err(RuntimeError::ValueError(
                "The VALUE_WITH_FAKE_GLOBALS format is for internal use only".into(),
            ));
        }
        match self.annotation_call(annotate, format.clone()) {
            Ok(result) => return Ok(result),
            Err(error) if self.error_matches(&error, BuiltinType::NotImplementedError)? => {
                self.annotation_suppress(error)?
            }
            Err(error) => return Err(error),
        }
        if self.annotation_format_is(&format, 4)? {
            match self.annotation_call(annotate, Value::Object(self.annotation_format(2)?)) {
                Ok(_) => {}
                Err(error) if self.error_matches(&error, BuiltinType::NotImplementedError)? => {
                    self.annotation_suppress(error)?;
                    let value = self
                        .annotation_call(annotate, Value::Object(self.annotation_format(1)?))?
                        .get()?;
                    return if is_evaluate {
                        let text = self.annotation_type_repr(value)?;
                        self.root(Value::from(text))
                    } else {
                        self.annotations_to_string(value)
                    };
                }
                Err(error) if self.error_matches(&error, BuiltinType::Exception)? => {
                    self.annotation_suppress(error)?
                }
                Err(error) => return Err(error),
            }
            let (context, _) =
                self.annotation_fake_context(annotate, owner, AnnotationMode::String, false)?;
            let _context = self.root(Value::Object(context))?;
            let value = self.call_annotation_evaluator(annotate, context)?.get()?;
            if is_evaluate {
                let text = self.annotation_stringify_single(value)?;
                return self.root(Value::from(text));
            }
            return self.annotation_stringify_mapping(value, false);
        }
        if self.annotation_format_is(&format, 3)? {
            let (context, cells) = self.annotation_fake_context(
                annotate,
                owner.clone(),
                AnnotationMode::ForwardRef,
                true,
            )?;
            let _context = self.root(Value::Object(context))?;
            match self.call_annotation_evaluator(annotate, context) {
                Ok(value) => {
                    self.finalize_annotation_context(context, cells)?;
                    return Ok(value);
                }
                Err(error) if self.error_matches(&error, BuiltinType::NotImplementedError)? => {
                    self.annotation_suppress(error)?;
                    return self
                        .annotation_call(annotate, Value::Object(self.annotation_format(1)?));
                }
                Err(error) if self.error_matches(&error, BuiltinType::Exception)? => {
                    self.annotation_suppress(error)?
                }
                Err(error) => return Err(error),
            }
            let (context, cells) =
                self.annotation_fake_context(annotate, owner, AnnotationMode::ForwardRef, false)?;
            let _context = self.root(Value::Object(context))?;
            let value = self.call_annotation_evaluator(annotate, context)?.get()?;
            self.finalize_annotation_context(context, cells)?;
            if is_evaluate {
                return match value
                    .object()
                    .filter(|h| self.kind(*h) == Ok(ObjectKind::ForwardRef))
                {
                    Some(reference) => self.root(self.forward_ref_evaluate(
                        reference,
                        ForwardRefEvaluation {
                            format: Value::Object(self.annotation_format(3)?),
                            ..Default::default()
                        },
                    )?),
                    None => self.root(value),
                };
            }
            let dictionary = self.annotation_dictionary(value)?;
            let result = self.dict()?;
            let root = self.root(Value::Object(result))?;
            for (key, value) in self.dict_items(dictionary)? {
                let value = if let Some(reference) = value
                    .object()
                    .filter(|h| self.kind(*h) == Ok(ObjectKind::ForwardRef))
                {
                    self.forward_ref_evaluate(
                        reference,
                        ForwardRefEvaluation {
                            format: Value::Object(self.annotation_format(3)?),
                            ..Default::default()
                        },
                    )?
                } else {
                    value
                };
                self.dict_set(result, key, value)?;
            }
            return Ok(root);
        }
        if self.annotation_format_is(&format, 1)? {
            return Err(RuntimeError::RuntimeError(
                "annotate function does not support VALUE format".into(),
            ));
        }
        Err(RuntimeError::ValueError(format!(
            "Invalid format: {}",
            crate::representation_value(self, &format)?
        )))
    }
    fn annotation_dictionary(&self, value: Value) -> RuntimeResult<ObjectHandle> {
        value
            .object()
            .filter(|h| self.kind(*h) == Ok(ObjectKind::Dict))
            .ok_or(RuntimeError::Unsupported(
                "annotation mapping operations currently require an actual dictionary",
            ))
    }
    pub fn annotation_type_repr(&mut self, value: Value) -> RuntimeResult<String> {
        let _value = self.root(value.clone())?;
        if let Some(handle) = value.object() {
            match self.kind(handle)? {
                ObjectKind::Type | ObjectKind::Function => {
                    let module = self.get_attribute(value.clone(), "__module__")?.get()?;
                    let qualname = self.get_attribute(value, "__qualname__")?.get()?;
                    return if module == Value::from("builtins") {
                        crate::string_value(self, &qualname)
                    } else {
                        Ok(format!(
                            "{}.{}",
                            crate::string_value(self, &module)?,
                            crate::string_value(self, &qualname)?
                        ))
                    };
                }
                ObjectKind::Ellipsis => return Ok("...".into()),
                ObjectKind::Template => {
                    return Err(RuntimeError::Unsupported(
                        "annotation Template AST rendering is not implemented",
                    ));
                }
                _ => {}
            }
        }
        crate::representation_value(self, &value)
    }
    fn annotation_stringify_single(&mut self, value: Value) -> RuntimeResult<String> {
        match value {
            Value::Unicode(value) => Ok(value.to_string()),
            Value::Object(handle) if self.kind(handle)? == ObjectKind::Ellipsis => Ok("...".into()),
            Value::Object(handle) if self.kind(handle)? == ObjectKind::Template => Err(
                RuntimeError::Unsupported("annotation Template AST rendering is not implemented"),
            ),
            value => crate::representation_value(self, &value),
        }
    }
    fn annotation_stringify_mapping(
        &mut self,
        value: Value,
        type_repr: bool,
    ) -> RuntimeResult<RootGuard> {
        let dictionary = self.annotation_dictionary(value)?;
        let _input = self.root(Value::Object(dictionary))?;
        let result = self.dict()?;
        let root = self.root(Value::Object(result))?;
        for (key, value) in self.dict_items(dictionary)? {
            let value = match value {
                Value::Unicode(value) => value.to_string(),
                value if type_repr => self.annotation_type_repr(value)?,
                value => self.annotation_stringify_single(value)?,
            };
            self.dict_set(result, key, Value::from(value))?;
        }
        Ok(root)
    }
    pub fn annotations_to_string(&mut self, value: Value) -> RuntimeResult<RootGuard> {
        self.annotation_stringify_mapping(value, true)
    }
    fn annotation_dunder(&mut self, owner: Value) -> RuntimeResult<Option<ObjectHandle>> {
        let value = if let Some(class) = owner
            .object()
            .filter(|h| self.kind(*h) == Ok(ObjectKind::Type))
        {
            match self.owner_annotation_attribute(class, "__annotations__") {
                Ok(value) => Some(value.get()?),
                Err(error) if self.error_matches(&error, BuiltinType::AttributeError)? => {
                    self.annotation_suppress(error)?;
                    None
                }
                Err(error) => return Err(error),
            }
        } else {
            self.annotation_optional(owner.clone(), "__annotations__")?
        };
        match value {
            None | Some(Value::None) => Ok(None),
            Some(value) => match value
                .object()
                .filter(|h| self.kind(*h) == Ok(ObjectKind::Dict))
            {
                Some(value) => Ok(Some(value)),
                None => Err(RuntimeError::ValueError(format!(
                    "{}.__annotations__ is neither a dict nor None",
                    crate::representation_value(self, &owner)?
                ))),
            },
        }
    }
    fn annotation_owned_call(
        &mut self,
        owner: Value,
        format: Value,
    ) -> RuntimeResult<Option<ObjectHandle>> {
        let Some(annotate) = self
            .annotation_optional(owner.clone(), "__annotate__")?
            .filter(|v| !matches!(v, Value::None))
        else {
            return Ok(None);
        };
        let annotate = callable(self, &annotate)?;
        let value = self
            .call_annotate_function(annotate, format, owner.clone(), false)?
            .get()?;
        match value
            .object()
            .filter(|h| self.kind(*h) == Ok(ObjectKind::Dict))
        {
            Some(value) => Ok(Some(value)),
            None => Err(RuntimeError::ValueError(format!(
                "{}.__annotate__ returned a non-dict",
                crate::representation_value(self, &owner)?
            ))),
        }
    }
    pub fn get_annotations(
        &mut self,
        owner: Value,
        options: GetAnnotationsOptions,
    ) -> RuntimeResult<RootGuard> {
        let _roots = [
            self.root(owner.clone())?,
            self.root(options.format.clone())?,
        ];
        if options.eval_str
            && crate::truthy(
                self,
                &crate::compare_values(
                    self,
                    options.format.clone(),
                    Value::Object(self.annotation_format(1)?),
                    Comparison::NotEqual,
                )?,
            )?
        {
            return Err(RuntimeError::ValueError(
                "eval_str=True is only supported with format=Format.VALUE".into(),
            ));
        }
        let value_format = self.annotation_format_is(&options.format, 1)?;
        let annotations = if value_format {
            match self.annotation_dunder(owner.clone())? {
                Some(value) => Some(value),
                None => self.annotation_owned_call(owner.clone(), options.format.clone())?,
            }
        } else if self.annotation_format_is(&options.format, 3)? {
            match self.annotation_dunder(owner.clone()) {
                Ok(Some(value)) => return self.copy_annotations(value, false),
                Ok(None) => {}
                Err(error) if self.error_matches(&error, BuiltinType::Exception)? => {
                    self.annotation_suppress(error)?
                }
                Err(error) => return Err(error),
            };
            match self.annotation_owned_call(owner.clone(), options.format.clone())? {
                Some(value) => Some(value),
                None => self.annotation_dunder(owner.clone())?,
            }
        } else if self.annotation_format_is(&options.format, 4)? {
            match self.annotation_owned_call(owner.clone(), options.format.clone())? {
                Some(value) => return self.copy_annotations(value, false),
                None => match self.annotation_dunder(owner.clone())? {
                    Some(value) => return self.annotations_to_string(Value::Object(value)),
                    None => None,
                },
            }
        } else if self.annotation_format_is(&options.format, 2)? {
            return Err(RuntimeError::ValueError(
                "The VALUE_WITH_FAKE_GLOBALS format is for internal use only".into(),
            ));
        } else {
            return Err(RuntimeError::ValueError(format!(
                "Unsupported format {}",
                crate::representation_value(self, &options.format)?
            )));
        };
        match annotations {
            Some(value) => self.copy_annotations(value, options.eval_str),
            None if owner
                .object()
                .is_some_and(|h| self.kind(h) == Ok(ObjectKind::Type))
                || self.annotation_callable(&owner)? =>
            {
                self.root(Value::Object(self.dict()?))
            }
            None => Err(RuntimeError::TypeError(format!(
                "{} does not have annotations",
                crate::representation_value(self, &owner)?
            ))),
        }
    }
    fn copy_annotations(
        &self,
        dictionary: ObjectHandle,
        eval_str: bool,
    ) -> RuntimeResult<RootGuard> {
        let _input = self.root(Value::Object(dictionary))?;
        let values = self.dict_items(dictionary)?;
        if eval_str
            && values
                .iter()
                .any(|(_, value)| matches!(value, Value::Unicode(_)))
        {
            return Err(RuntimeError::Unsupported(
                "eval_str annotation evaluation requires a registered native expression evaluator",
            ));
        }
        let result = self.dict()?;
        let root = self.root(Value::Object(result))?;
        for (key, value) in values {
            self.dict_set(result, key, value)?;
        }
        Ok(root)
    }
}
pub fn initialize_annotationlib(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let module = environment.ok_or_else(|| {
        RuntimeError::RuntimeError("annotationlib initializer requires its actual module".into())
    })?;
    heap.set_attr(module, "__builtins__", Value::Object(heap.builtins()?))?;
    heap.set_attr(
        module,
        "__doc__",
        Value::from("Helpers for introspecting and wrapping annotations."),
    )?;
    heap.set_attr(
        module,
        "Format",
        Value::Object(heap.annotation_format_type()?),
    )?;
    heap.set_attr(
        module,
        "ForwardRef",
        Value::Object(heap.annotation_forward_ref_type()?),
    )?;
    let value = Value::Object(heap.annotation_format(1)?);
    let keyword = ParameterKind::KeywordOnly;
    let positional = ParameterKind::PositionalOrKeyword;
    let owner = Parameter::defaulted("owner", keyword, Value::None);
    for (name, code, parameters) in [
        (
            "call_annotate_function",
            call_annotate as NativeCode,
            vec![
                Parameter::required("annotate", positional),
                Parameter::required("format", positional),
                owner.clone(),
                Parameter::defaulted("_is_evaluate", keyword, Value::Bool(false)),
            ],
        ),
        (
            "call_evaluate_function",
            call_evaluate,
            vec![
                Parameter::required("evaluate", positional),
                Parameter::required("format", positional),
                owner,
            ],
        ),
        (
            "get_annotations",
            get,
            vec![
                Parameter::required("obj", positional),
                Parameter::defaulted("globals", keyword, Value::None),
                Parameter::defaulted("locals", keyword, Value::None),
                Parameter::defaulted("eval_str", keyword, Value::Bool(false)),
                Parameter::defaulted("format", keyword, value),
            ],
        ),
        (
            "annotations_to_string",
            to_string,
            vec![Parameter::required("annotations", positional)],
        ),
        (
            "type_repr",
            type_repr,
            vec![Parameter::required("value", positional)],
        ),
        (
            "get_annotate_from_class_namespace",
            from_namespace,
            vec![Parameter::required("obj", positional)],
        ),
    ] {
        let function = heap.function_with_globals(
            NativeFunction {
                code,
                environment: Some(module),
                metadata: FunctionMetadata {
                    name: name.into(),
                    qualname: name.into(),
                    module: "annotationlib".into(),
                    signature: Signature {
                        parameters,
                        ..Default::default()
                    },
                    ..Default::default()
                },
            },
            module,
            None,
        )?;
        heap.set_attr(module, name, Value::Object(function))?;
    }
    let all = heap.list(
        [
            "Format",
            "ForwardRef",
            "call_annotate_function",
            "call_evaluate_function",
            "get_annotate_from_class_namespace",
            "get_annotations",
            "annotations_to_string",
            "type_repr",
        ]
        .into_iter()
        .map(Value::from)
        .collect(),
    )?;
    heap.set_attr(module, "__all__", Value::Object(all))?;
    Ok(Value::None)
}
fn callable(heap: &Heap, value: &Value) -> RuntimeResult<ObjectHandle> {
    match value.object() {
        Some(value) => {
            heap.validate(&Value::Object(value))?;
            Ok(value)
        }
        None => Err(RuntimeError::TypeError(format!(
            "'{}' object is not callable",
            heap.type_metadata(heap.type_of(value)?)?.name
        ))),
    }
}
fn call_annotate(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    heap.call_annotate_function(
        callable(heap, call.get("annotate").expect("arg"))?,
        call.get("format").expect("format").clone(),
        call.get("owner").expect("owner").clone(),
        crate::truthy(heap, call.get("_is_evaluate").expect("flag"))?,
    )?
    .get()
}
fn call_evaluate(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    heap.call_annotate_function(
        callable(heap, call.get("evaluate").expect("arg"))?,
        call.get("format").expect("format").clone(),
        call.get("owner").expect("owner").clone(),
        true,
    )?
    .get()
}
fn get(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    heap.get_annotations(
        call.get("obj").expect("obj").clone(),
        GetAnnotationsOptions {
            globals: call.get("globals").and_then(Value::object),
            locals: call.get("locals").and_then(Value::object),
            eval_str: crate::truthy(heap, call.get("eval_str").expect("flag"))?,
            format: call.get("format").expect("format").clone(),
        },
    )?
    .get()
}
fn to_string(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    heap.annotations_to_string(call.get("annotations").expect("annotations").clone())?
        .get()
}
fn type_repr(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::from(heap.annotation_type_repr(
        call.get("value").expect("value").clone(),
    )?))
}
fn from_namespace(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let obj = call.get("obj").expect("obj").clone();
    match crate::get_item(heap, obj.clone(), Value::from("__annotate__")) {
        Ok(value) => Ok(value),
        Err(error) if heap.error_matches(&error, BuiltinType::KeyError)? => {
            heap.annotation_suppress(error)?;
            let method = heap
                .get_attribute(obj, "get")?
                .get()?
                .object()
                .ok_or_else(|| RuntimeError::TypeError("namespace get is not callable".into()))?;
            heap.call(
                method,
                CallArgs {
                    arguments: vec![
                        Argument::Positional(Value::from("__annotate_func__")),
                        Argument::Positional(Value::None),
                    ],
                },
            )?
            .get()
        }
        Err(error) => Err(error),
    }
}
