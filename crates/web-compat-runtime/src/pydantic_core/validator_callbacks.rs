//! Managed CoreSchema validation calls and callable wrap handlers.
use super::model::{
    FieldPlan, allowed, fields, lookup, required, serialize_any, text, validator_error,
};
use super::model_graph::{
    GraphCompiler, Score, SerializationState, ValidationScope, ValidationSnapshot, ValidationState,
};
use super::schema::{
    NativeValidation, raise_callback_validation_error, unpack_callback_validation_error,
};
use super::schema_serialization::SerializationOverride;
use super::*;
use std::cell::{Cell, RefCell};

const INFO: &str = "pydantic_core._pydantic_core.ValidationInfo";
const HANDLER: &str = "pydantic_core._pydantic_core.ValidatorCallable";

#[derive(Debug)]
pub(crate) struct ValidationInfo {
    pub(super) scope: ValidationScope,
    json: bool,
}

pub(crate) struct WrapHandler {
    inner: Rc<FieldPlan>,
    state: RefCell<ValidationSnapshot>,
    score: Cell<Option<Score>>,
    validation_error: ObjectHandle,
}

impl std::fmt::Debug for WrapHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ValidatorCallable")
    }
}

impl WrapHandler {
    pub(super) fn edges(&self) -> Vec<Value> {
        let mut values = vec![Value::Object(self.validation_error)];
        self.inner.edges(&mut values);
        self.state.borrow().edges(&mut values);
        values
    }
}

pub(super) struct CallbackPlan {
    function: Value,
    label: String,
    info: Option<ObjectHandle>,
    field_name: Option<Value>,
    wrapped: Option<(ObjectHandle, Rc<FieldPlan>)>,
    validation_error: ObjectHandle,
    serialization: Option<SerializationOverride>,
}

impl CallbackPlan {
    pub(super) fn compile(
        context: &mut GraphCompiler<'_>,
        record: &[(String, Value)],
        strict: Option<bool>,
        depth: usize,
        wrap: bool,
    ) -> RuntimeResult<Self> {
        allowed(
            record,
            &[
                "type",
                "schema",
                "function",
                "metadata",
                "ref",
                "serialization",
                "json_schema_input_schema",
            ],
        )?;
        let heap = context.heap;
        let description = fields(heap, required(record, "function")?)?;
        allowed(&description, &["type", "function", "field_name"])?;
        let function = required(&description, "function")?.clone();
        let info = match text(heap, required(&description, "type")?, "function.type")?.as_str() {
            "no-info" => None,
            "with-info" => Some(hidden_type(heap, INFO)?),
            _ => {
                return Err(RuntimeError::TypeError(
                    "invalid native validator function arguments".into(),
                ));
            }
        };
        let field_name = lookup(&description, "field_name").cloned();
        if let Some(name) = &field_name {
            text(heap, name, "field_name")?;
        }
        let wrapped = if wrap {
            let handler = hidden_type(heap, HANDLER)?;
            let inner = FieldPlan::compile(
                context,
                required(record, "schema")?,
                strict,
                None,
                depth + 1,
            )?;
            Some((handler, Rc::new(inner)))
        } else {
            None
        };
        let label = callable_name(heap, &function)?;
        let validation_error = module_export(heap, context.module, "ValidationError")?;
        let serialization = if let (Some(module), Some(specification)) =
            (context.serializer_module, lookup(record, "serialization"))
        {
            Some(SerializationOverride::compile(
                heap,
                module,
                specification.clone(),
            )?)
        } else {
            None
        };
        Ok(Self {
            function,
            label,
            info,
            field_name,
            wrapped,
            validation_error,
            serialization,
        })
    }

    pub(super) fn edges(&self, output: &mut Vec<Value>) {
        output.extend([self.function.clone(), Value::Object(self.validation_error)]);
        output.extend(self.info.map(Value::Object));
        output.extend(self.field_name.clone());
        if let Some((handler, inner)) = &self.wrapped {
            output.push(Value::Object(*handler));
            inner.edges(output);
        }
        if let Some(serializer) = &self.serialization {
            output.extend(serializer.edges());
        }
    }

    pub(super) fn title(&self) -> String {
        let kind = if self.wrapped.is_some() {
            "wrap"
        } else {
            "plain"
        };
        format!("function-{kind}[{}()]", self.label)
    }

    pub(super) fn validate(
        &self,
        heap: &mut Heap,
        input: &Value,
        state: &mut ValidationState<'_>,
    ) -> NativeValidation {
        let mut args = CallArgs::default();
        args.positional(input.clone());
        let mut roots = Vec::new();
        let handler = if let Some((class, inner)) = &self.wrapped {
            let handler = Rc::new(WrapHandler {
                inner: inner.clone(),
                state: RefCell::new(state.snapshot()),
                score: Cell::new(None),
                validation_error: self.validation_error,
            });
            let value = allocate(
                heap,
                *class,
                PydanticObject::ValidatorCallable(handler.clone()),
            )?;
            roots.push(heap.root(value.clone())?);
            args.positional(value);
            Some(handler)
        } else {
            None
        };
        if let Some(class) = self.info {
            let mut scope = state.scope.clone();
            if scope.field_name == Value::None {
                if let Some(name) = &self.field_name {
                    scope.field_name = name.clone();
                }
            }
            let value = allocate(
                heap,
                class,
                PydanticObject::ValidationInfo(ValidationInfo {
                    scope,
                    json: state.options.json,
                }),
            )?;
            roots.push(heap.root(value.clone())?);
            args.positional(value);
        }
        let result = heap.call_value(self.function.clone(), args);
        if let Some(handler) = handler {
            // An escaped handler stays callable without its old active ancestors.
            handler.state.borrow_mut().detach();
            if let Some(score) = handler.score.get() {
                state.score.merge(score);
            }
        }
        match result {
            Ok(result) => result.get().map(Ok),
            Err(error) => {
                if let RuntimeError::Raised(object) = &error
                    && heap.exception_matches(*object, self.validation_error)?
                {
                    return Ok(Err(unpack_callback_validation_error(heap, *object)?));
                }
                validator_error(heap, input, error)
            }
        }
    }

    pub(super) fn serialize(
        &self,
        heap: &mut Heap,
        value: &Value,
        state: &mut SerializationState<'_>,
    ) -> RuntimeResult<Value> {
        if let Some(serializer) = &self.serialization
            && let Some(output) = serializer.apply(heap, value, state.session.options)?
        {
            return Ok(output);
        }
        if let Some((_, inner)) = &self.wrapped
            && inner.matches_output(heap, value, state.definitions(), 0)?
        {
            return inner.serialize(heap, value, state);
        }
        serialize_any(heap, value, state.json)
    }
}

pub(super) fn callable_name(heap: &Heap, value: &Value) -> RuntimeResult<String> {
    if let Some(handle) = value.object() {
        let function = match heap.kind(handle)? {
            ObjectKind::Function => Some(handle),
            ObjectKind::BoundMethod => Some(heap.bound_parts(handle)?.0),
            _ => None,
        };
        if let Some(function) = function
            && heap.kind(function)? == ObjectKind::Function
            && let Some(Value::Unicode(name)) = heap.function_attribute(function, "__name__")?
        {
            return Ok(name.to_string());
        }
    }
    Ok(heap.type_metadata(heap.type_of(value)?)?.name)
}

fn hidden_type(heap: &Heap, key: &'static str) -> RuntimeResult<ObjectHandle> {
    heap.cached_native_class(key)?
        .ok_or(RuntimeError::Unsupported(
            "native pydantic validator callback type was not initialized",
        ))
}

pub(super) fn initialize(heap: &Heap, module: ObjectHandle) -> RuntimeResult<()> {
    let info = class(
        heap,
        module,
        "ValidationInfo",
        BuiltinType::Object,
        Some(private_new),
    )?;
    heap.cache_native_class(INFO, info)?;
    heap.remove_attr(module, "ValidationInfo")?;
    for (name, getter) in [
        ("config", info_config as NativeCode),
        ("context", info_context),
        ("data", info_data),
        ("field_name", info_field_name),
        ("mode", info_mode),
    ] {
        install_getter(heap, info, name, getter)?;
    }
    let handler = class(
        heap,
        module,
        "ValidatorCallable",
        BuiltinType::Object,
        Some(private_new),
    )?;
    heap.cache_native_class(HANDLER, handler)?;
    heap.remove_attr(module, "ValidatorCallable")?;
    install_methods(heap, handler, &[("__call__", handler_call)])
}

fn private_new(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let (class, _) = constructor_arguments(call)?;
    let name = heap.type_metadata(class)?.name;
    Err(RuntimeError::TypeError(format!(
        "cannot create '{name}' instances"
    )))
}

fn info_get(
    heap: &Heap,
    env: Option<ObjectHandle>,
    get: impl FnOnce(&ValidationInfo) -> Value,
) -> RuntimeResult<Value> {
    let payload = payload(heap, env)?;
    let PydanticObject::ValidationInfo(info) = payload.as_ref() else {
        return Err(RuntimeError::TypeError("expected ValidationInfo".into()));
    };
    Ok(get(info))
}

macro_rules! info_getter {
    ($name:ident, $field:ident) => {
        fn $name(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
            info_get(heap, env, |info| info.scope.$field.clone())
        }
    };
}
info_getter!(info_config, config);
info_getter!(info_context, context);
info_getter!(info_data, data);
info_getter!(info_field_name, field_name);

fn info_mode(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    info_get(heap, env, |info| {
        Value::from(if info.json { "json" } else { "python" })
    })
}

fn handler_call(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let args = parse_arguments(
        &call,
        "ValidatorCallable",
        &["input_value", "outer_location"],
        2,
        1,
    )?;
    let input = args[0].as_ref().expect("required handler input");
    let outer = match &args[1] {
        None | Some(Value::None) => None,
        Some(Value::Int(value)) => Some(pyrustc_web_compat_core::bigint_json(value)),
        Some(value) => {
            if let Some(text) = heap.native_unicode(value)? {
                Some(serde_json::Value::from(text.as_ref()))
            } else {
                return Err(RuntimeError::TypeError(
                    "outer_location must be int or str".into(),
                ));
            }
        }
    };
    let payload = payload(heap, env)?;
    let PydanticObject::ValidatorCallable(handler) = payload.as_ref() else {
        return Err(RuntimeError::TypeError("expected ValidatorCallable".into()));
    };
    let snapshot = handler.state.borrow().clone();
    let mut state = snapshot.resume();
    match handler
        .inner
        .validate_with_instance(heap, input, &mut state, None)?
    {
        Ok(value) => {
            handler.score.set(Some(state.score));
            Ok(value)
        }
        Err(mut errors) => {
            if let Some(outer) = outer {
                for error in &mut errors {
                    error.line.loc.insert(0, outer.clone());
                }
            }
            raise_callback_validation_error(heap, handler.validation_error, errors)
        }
    }
}
