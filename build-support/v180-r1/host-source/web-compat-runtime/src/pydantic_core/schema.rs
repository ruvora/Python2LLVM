use super::*;
use json::{Projection, materialize, project};
use model::ModelOptions;
use model_decimal::DecimalPlan;
use model_graph::{ModelGraph, outer_title};
use pyrustc_web_compat_core::{LineError, NativeSchema};
use schema_serialization::SerializationOverride;
use serde_json::{Map, Value as Json};
use std::cell::RefCell;
use std::fmt;

const SERIALIZER_CLASS: &str = "pydantic_core._pydantic_core.SchemaSerializer";

pub(super) type NativeValidation = RuntimeResult<Result<Value, Vec<NativeLineError>>>;

pub(super) struct NativeLineError {
    pub line: LineError,
    original: Option<(RootGuard, RootGuard)>,
    custom: bool,
}

impl From<LineError> for NativeLineError {
    fn from(line: LineError) -> Self {
        Self {
            line,
            original: None,
            custom: false,
        }
    }
}

impl NativeLineError {
    pub(super) fn with_original(
        self,
        heap: &Heap,
        input: Value,
        context: Value,
    ) -> RuntimeResult<Self> {
        Ok(Self {
            line: self.line,
            original: Some((heap.root(input)?, heap.root(context)?)),
            custom: self.custom,
        })
    }
}

fn validation_lines(lines: Vec<LineError>) -> Vec<NativeLineError> {
    lines.into_iter().map(NativeLineError::from).collect()
}

pub(crate) struct CompiledSchema {
    plan: SchemaPlan,
    title: String,
    validation_error: ObjectHandle,
    hide_input: bool,
    serialization: Option<SerializationOverride>,
    default_factory: Option<RootDefaultFactory>,
}

struct RootDefaultFactory {
    callable: Value,
    undefined: ObjectHandle,
    validate_default: bool,
    serialization: Option<SerializationOverride>,
}

impl RootDefaultFactory {
    fn build_value(
        &self,
        heap: &mut Heap,
        plan: &SchemaPlan,
        args: &[Option<Value>],
    ) -> NativeValidation {
        let value = heap.call_value(self.callable.clone(), CallArgs::default())?;
        if !self.validate_default {
            return Ok(Ok(value.get()?));
        }
        let mut args = args.to_vec();
        args[0] = Some(value.get()?);
        validated_python(heap, plan, &args)
    }
}

enum SchemaPlan {
    Primitive { plan: NativeSchema, any: bool },
    Model(ModelGraph),
    Decimal(DecimalPlan),
}

impl CompiledSchema {
    fn factory_for_input(&self, input: &Value) -> Option<&RootDefaultFactory> {
        self.default_factory.as_ref().filter(|factory| input.object() == Some(factory.undefined))
    }

    pub(super) fn edges(&self) -> Vec<Value> {
        let mut edges = vec![Value::Object(self.validation_error)];
        if let Some(serialization) = &self.serialization {
            edges.extend(serialization.edges());
        }
        if let Some(default) = &self.default_factory {
            edges.extend([default.callable.clone(), Value::Object(default.undefined)]);
            if let Some(serialization) = &default.serialization {
                edges.extend(serialization.edges());
            }
        }
        match &self.plan {
            SchemaPlan::Model(plan) => plan.edges(&mut edges),
            SchemaPlan::Decimal(plan) => plan.edges(&mut edges),
            SchemaPlan::Primitive { .. } => {}
        }
        edges
    }
}

impl fmt::Debug for CompiledSchema {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CompiledSchema")
            .field("title", &self.title)
            .finish_non_exhaustive()
    }
}

/// CoreConfig.strict applies recursively, while a strict flag on a specific
/// schema constrains only that node's input.
fn strict_config(schema: &mut Json) {
    let Some(schema) = schema.as_object_mut() else {
        return;
    };
    if schema
        .get("type")
        .and_then(Json::as_str)
        .is_some_and(|kind| matches!(kind, "int" | "str" | "bool" | "float" | "list" | "typed-dict"))
    {
        schema.entry("strict").or_insert(Json::Bool(true));
    }
    for key in ["schema", "items_schema"] {
        if let Some(child) = schema.get_mut(key) {
            strict_config(child);
        }
    }
    if let Some(fields) = schema.get_mut("fields").and_then(Json::as_object_mut) {
        for field in fields.values_mut() {
            if let Some(child) = field.get_mut("schema") {
                strict_config(child);
            }
        }
    }
}

pub(super) fn schema_title(raw: &Json) -> String {
    let name = raw.get("type").and_then(Json::as_str).unwrap_or("unknown");
    match name {
        "int"
            if ["le", "lt", "ge", "gt", "multiple_of"]
                .iter()
                .any(|key| raw.get(*key).is_some()) =>
        {
            "constrained-int".into()
        }
        "str"
            if ["min_length", "max_length"]
                .iter()
                .any(|key| raw.get(*key).is_some()) =>
        {
            "constrained-str".into()
        }
        "list" => format!(
            "list[{}]",
            schema_title(raw.get("items_schema").unwrap_or(&Json::Null))
        ),
        "nullable" | "default" => {
            format!(
                "{name}[{}]",
                schema_title(raw.get("schema").unwrap_or(&Json::Null))
            )
        }
        _ => name.into(),
    }
}

fn schema_exception(
    heap: &Heap,
    module: ObjectHandle,
    message: String,
) -> RuntimeResult<RuntimeError> {
    let class = module_export(heap, module, "SchemaError")?;
    let error = heap.exception_of(class, vec![Value::from(message)], None)?;
    heap.raise(error)
}

fn schema_new(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    compile_schema(heap, env, call, false)
}

fn serializer_new(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    compile_schema(heap, env, call, true)
}

fn compile_root_factory(
    heap: &Heap,
    module: ObjectHandle,
    source: ObjectHandle,
    config: Option<&Value>,
    compile_serialization: bool,
) -> RuntimeResult<(ObjectHandle, RootDefaultFactory)> {
    use model::{allowed, fields, lookup, required};

    let node = fields(heap, &Value::Object(source))?;
    allowed(&node, &[
        "type", "schema", "default", "default_factory", "default_factory_takes_data",
        "validate_default", "on_error", "metadata", "serialization",
    ])?;
    if lookup(&node, "default").is_some() {
        return Err(RuntimeError::ValueError(
            "'default' and 'default_factory' cannot be used together".into(),
        ));
    }
    if lookup(&node, "default_factory_takes_data").is_some_and(|value| *value != Value::Bool(false)) {
        return Err(RuntimeError::Unsupported("root default factory with validated data"));
    }
    if lookup(&node, "on_error").is_some_and(|value| *value != Value::from("raise")) {
        return Err(RuntimeError::Unsupported("root default factory on_error mode"));
    }
    let child = required(&node, "schema")?.object()
        .filter(|handle| heap.kind(*handle) == Ok(ObjectKind::Dict))
        .ok_or_else(|| RuntimeError::TypeError("default schema child must be a dictionary".into()))?;
    let validate_default = match lookup(&node, "validate_default").cloned() {
        Some(value) => Some(value),
        None => match config.filter(|value| **value != Value::None) {
            Some(config) => lookup(&fields(heap, config)?, "validate_default").cloned(),
            None => None,
        },
    };
    let validate_default = match validate_default {
        None => false,
        Some(Value::Bool(value)) => value,
        _ => return Err(RuntimeError::TypeError("validate_default must be a boolean".into())),
    };
    let serialization = if compile_serialization {
        lookup(&node, "serialization")
            .map(|value| SerializationOverride::compile(heap, module, value.clone()))
            .transpose()?
    } else {
        None
    };
    Ok((child, RootDefaultFactory {
        callable: required(&node, "default_factory")?.clone(),
        undefined: module_export(heap, module, "PydanticUndefined")?,
        validate_default,
        serialization,
    }))
}

fn default_title(child: String, factory: &Option<RootDefaultFactory>) -> String {
    if factory.is_some() { format!("default[{child}]") } else { child }
}

fn compile_schema(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
    compile_serialization: bool,
) -> RuntimeResult<Value> {
    let (class, call) = constructor_arguments(call)?;
    let module =
        env.ok_or_else(|| RuntimeError::TypeError("missing pydantic-core module".into()))?;
    let label = heap.type_metadata(class)?.name;
    let args = parse_arguments(&call, &label, &["schema", "config", "_use_prebuilt"], 3, 1)?;
    if args[2]
        .as_ref()
        .is_some_and(|value| !matches!(value, Value::Bool(_)))
    {
        return Err(RuntimeError::TypeError(
            "_use_prebuilt should be a boolean".into(),
        ));
    }
    let source = args[0]
        .as_ref()
        .expect("required schema")
        .object()
        .ok_or_else(|| RuntimeError::TypeError("CoreSchema must be a dictionary".into()))?;
    let _source = heap.root(Value::Object(source))?;
    let schema_type = heap.dict_get(source, &Value::from("type"))?;
    let (source, default_factory, schema_type) = if schema_type == Some(Value::from("default"))
        && heap.dict_get(source, &Value::from("default_factory"))?.is_some()
    {
        let (child, factory) = match compile_root_factory(heap, module, source, args[1].as_ref(), compile_serialization) {
            Ok(wrapper) => wrapper,
            Err(error @ RuntimeError::Raised(_)) => return Err(error),
            Err(error) => return Err(schema_exception(heap, module, format!("Native root default CoreSchema: {error:?}"))?),
        };
        (child, Some(factory), heap.dict_get(child, &Value::from("type"))?)
    } else {
        (source, None, schema_type)
    };
    if schema_type == Some(Value::from("decimal")) {
        let mut data = compile_decimal(
            heap,
            module,
            source,
            args[1].as_ref(),
            compile_serialization,
            default_factory.is_some(),
        )?;
        if default_factory.is_some() && outer_title(heap, args[1].as_ref())?.is_none() {
            data.title = default_title(data.title, &default_factory);
        }
        data.default_factory = default_factory;
        return allocate(heap, class, PydanticObject::Schema(Rc::new(data)));
    }
    let managed = match &schema_type {
        Some(Value::Unicode(kind)) => match kind.as_ref() {
            "typed-dict" => model_collections::managed_typed_dict(&model::fields(
                heap,
                &Value::Object(source),
            )?),
            "model" | "definitions" | "definition-ref" | "dict" | "union" | "url"
            | "function-after" | "function-wrap" | "function-plain" | "set" | "enum" => true,
            _ => false,
        },
        _ => false,
    };
    if managed {
        let plan = match ModelGraph::compile(
            heap,
            &Value::Object(source),
            args[1].as_ref(),
            module,
            compile_serialization,
        ) {
            Ok(plan) => plan,
            Err(error @ RuntimeError::Raised(_)) => return Err(error),
            Err(error) => {
                return Err(schema_exception(
                    heap,
                    module,
                    format!("Native object CoreSchema: {error:?}"),
                )?);
            }
        };
        let title = outer_title(heap, args[1].as_ref())?
            .unwrap_or(default_title(plan.title()?, &default_factory));
        let hide_input = plan.hide_input();
        let data = CompiledSchema {
            plan: SchemaPlan::Model(plan),
            title,
            validation_error: module_export(heap, module, "ValidationError")?,
            hide_input,
            serialization: None,
            default_factory,
        };
        return allocate(heap, class, PydanticObject::Schema(Rc::new(data)));
    }
    let mut raw = Map::new();
    let mut serialization = None;
    for (key, value) in heap.dict_items(source)? {
        let key = heap
            .native_unicode(&key)?
            .ok_or_else(|| RuntimeError::TypeError("CoreSchema key must be a string".into()))?;
        match key.as_ref() {
            "metadata" => {}
            "serialization" => {
                if compile_serialization {
                    serialization = Some(
                        SerializationOverride::compile(heap, module, value).map_err(|error| {
                            schema_exception(
                                heap,
                                module,
                                format!("Native CoreSchema serializer: {error:?}"),
                            )
                            .unwrap_or(error)
                        })?,
                    );
                }
            }
            _ => {
                raw.insert(
                    key.to_string(),
                    super::json::project_schema_option(heap, &key, &value)?,
                );
            }
        }
    }
    let any = raw.get("type").and_then(Json::as_str) == Some("any");
    let mut raw = Json::Object(raw);
    let mut title = default_title(schema_title(&raw), &default_factory);
    let mut hide_input = false;
    if let Some(config) = args[1].as_ref().filter(|value| **value != Value::None) {
        let config = if primitive_ignores_structure_options(&raw)
            && let Some(object) = config
                .object()
                .filter(|object| heap.kind(*object) == Ok(ObjectKind::Dict))
        {
            let mut projected = Map::new();
            for (key, value) in heap.dict_items(object)? {
                let key = heap.native_unicode(&key)?.ok_or(RuntimeError::Unsupported(
                    "pydantic-core mapping key is not a string",
                ))?;
                // These options are unused by this entire schema, including
                // any child plans. Skip them before converting Python values.
                if structure_option(&key) {
                    continue;
                }
                projected.insert(
                    key.to_string(),
                    project(heap, &value, Projection::Validation)?,
                );
            }
            Json::Object(projected)
        } else {
            project(heap, config, Projection::Validation)?
        };
        let config = config
            .as_object()
            .ok_or_else(|| RuntimeError::TypeError("CoreConfig must be a dictionary".into()))?;
        for (name, value) in config {
            match name.as_str() {
                "strict" if value.as_bool() == Some(true) => strict_config(&mut raw),
                "strict" if value.as_bool() == Some(false) => {}
                "validate_default" if default_factory.is_some()
                    && (value.as_bool() == Some(false)
                        || (value.as_bool() == Some(true) && !contains_default_node(&raw))) => {}
                "title" => {
                    title = value
                        .as_str()
                        .ok_or_else(|| {
                            RuntimeError::TypeError("CoreConfig.title must be a string".into())
                        })?
                        .into()
                }
                "hide_input_in_errors" => {
                    hide_input = value.as_bool().ok_or_else(|| {
                        RuntimeError::TypeError(
                            "CoreConfig.hide_input_in_errors must be a boolean".into(),
                        )
                    })?
                }
                _ => {
                    return Err(schema_exception(
                        heap,
                        module,
                        format!("Unsupported native CoreConfig option {name:?}"),
                    )?);
                }
            }
        }
    }
    let plan = match NativeSchema::compile_for_python(&raw) {
        Ok(plan) => plan,
        Err(error) => {
            return Err(schema_exception(
                heap,
                module,
                format!("Native CoreSchema compile error: {error}"),
            )?);
        }
    };
    let validation_error = module_export(heap, module, "ValidationError")?;
    let data = CompiledSchema {
        plan: SchemaPlan::Primitive { plan, any },
        title,
        validation_error,
        hide_input,
        serialization,
        default_factory,
    };
    allocate(heap, class, PydanticObject::Schema(Rc::new(data)))
}

fn structure_option(name: &str) -> bool {
    matches!(
        name,
        "extra_fields_behavior" | "validate_by_alias" | "validate_by_name"
    )
}

fn contains_default_node(schema: &Json) -> bool {
    schema.get("type").and_then(Json::as_str) == Some("default")
        || ["schema", "items_schema"].iter()
            .any(|key| schema.get(key).is_some_and(contains_default_node))
        || schema.get("fields").and_then(Json::as_object).is_some_and(|fields| {
            fields.values().any(|field| field.get("schema").is_some_and(contains_default_node))
        })
}

fn primitive_ignores_structure_options(schema: &Json) -> bool {
    match schema.get("type").and_then(Json::as_str) {
        Some("any" | "none" | "bool" | "int" | "float" | "str" | "literal") => true,
        Some("list") => schema
            .get("items_schema")
            .is_none_or(primitive_ignores_structure_options),
        Some("default" | "nullable" | "function-after") => schema
            .get("schema")
            .is_some_and(primitive_ignores_structure_options),
        // Structural nodes and their own config keep their existing admission
        // path. Unknown nodes cannot establish that these options are unused.
        _ => false,
    }
}

fn compile_decimal(
    heap: &Heap,
    module: ObjectHandle,
    schema: ObjectHandle,
    config: Option<&Value>,
    compile_serialization: bool,
    root_factory: bool,
) -> RuntimeResult<CompiledSchema> {
    let mut options = Vec::new();
    let mut serialization = None;
    for (key, value) in heap.dict_items(schema)? {
        let key = heap
            .native_unicode(&key)?
            .ok_or_else(|| RuntimeError::TypeError("CoreSchema key must be a string".into()))?;
        if key.as_ref() == "serialization" {
            if compile_serialization {
                serialization = Some(SerializationOverride::compile(heap, module, value)?);
            }
        } else {
            options.push((key.to_string(), value));
        }
    }
    let mut title = "decimal".to_owned();
    let mut hide_input = false;
    if let Some(config) = config.filter(|value| **value != Value::None) {
        let object = config
            .object()
            .ok_or_else(|| RuntimeError::TypeError("CoreConfig must be a dictionary".into()))?;
        for (key, value) in heap.dict_items(object)? {
            let key = heap
                .native_unicode(&key)?
                .ok_or_else(|| RuntimeError::TypeError("CoreConfig key must be a string".into()))?;
            match key.as_ref() {
                name if structure_option(name) => {}
                "validate_default" if root_factory && matches!(value, Value::Bool(_)) => {}
                "strict" | "allow_inf_nan" => {
                    if !options.iter().any(|(name, _)| name == key.as_ref()) {
                        options.push((key.to_string(), value));
                    }
                }
                "hide_input_in_errors" if matches!(value, Value::Bool(_)) => {
                    hide_input = value == Value::Bool(true)
                }
                "title" => {
                    title = heap
                        .native_unicode(&value)?
                        .ok_or_else(|| {
                            RuntimeError::TypeError("CoreConfig title must be a string".into())
                        })?
                        .to_string()
                }
                _ => {
                    return Err(schema_exception(
                        heap,
                        module,
                        format!("Unsupported native Decimal CoreConfig option {key:?}"),
                    )?);
                }
            }
        }
    }
    let plan = match DecimalPlan::compile(heap, &options, None) {
        Ok(plan) => plan,
        Err(error @ RuntimeError::Raised(_)) => return Err(error),
        Err(error) => {
            return Err(schema_exception(
                heap,
                module,
                format!("Native Decimal CoreSchema: {error:?}"),
            )?);
        }
    };
    Ok(CompiledSchema {
        plan: SchemaPlan::Decimal(plan),
        title,
        hide_input,
        serialization,
        default_factory: None,
        validation_error: module_export(heap, module, "ValidationError")?,
    })
}

fn compiled(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<Rc<CompiledSchema>> {
    match &*payload(heap, env)? {
        PydanticObject::Schema(schema) => Ok(schema.clone()),
        _ => Err(RuntimeError::TypeError(
            "expected native schema object".into(),
        )),
    }
}

fn schema_title_get(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    Ok(Value::from(compiled(heap, env)?.title.clone()))
}

const VALIDATOR_ARGUMENTS: &[&str] = &[
    "input",
    "strict",
    "extra",
    "from_attributes",
    "context",
    "self_instance",
    "allow_partial",
    "by_alias",
    "by_name",
];

fn validate_options(plan: &SchemaPlan, values: &[Option<Value>]) -> RuntimeResult<()> {
    let is_model = matches!(plan, SchemaPlan::Model(_));
    for (i, value) in values.iter().enumerate() {
        let Some(value) = value else { continue };
        let supported = match i {
            0 => matches!(value, Value::Bool(_) | Value::None),
            2 => matches!(value, Value::None | Value::Bool(_)),
            3 if is_model => true,
            4 if is_model => matches!(value, Value::Object(_) | Value::None),
            5 => *value == Value::Bool(false) || *value == Value::from("off"),
            6 | 7 if is_model => matches!(value, Value::Bool(_) | Value::None),
            _ => *value == Value::None,
        };
        if !supported {
            return Err(RuntimeError::Unsupported(
                "pydantic-core validation option is not implemented",
            ));
        }
    }
    Ok(())
}

fn boolean_arg(value: &Option<Value>) -> Option<bool> {
    match value {
        Some(Value::Bool(value)) => Some(*value),
        _ => None,
    }
}

fn validated_python(
    heap: &mut Heap,
    plan: &SchemaPlan,
    args: &[Option<Value>],
) -> NativeValidation {
    let input = args[0].as_ref().expect("required input");
    let strict = boolean_arg(&args[1]);
    let (plan, any) = match plan {
        SchemaPlan::Primitive { plan, any } => (plan, *any),
        SchemaPlan::Model(plan) => {
            let options = ModelOptions {
                strict,
                by_alias: boolean_arg(&args[7]),
                by_name: boolean_arg(&args[8]),
                from_attributes: boolean_arg(&args[3]),
                json: false,
            };
            return plan.validate(
                heap,
                input,
                options,
                args[5].as_ref().filter(|value| **value != Value::None),
                args[4].clone().unwrap_or(Value::None),
            );
        }
        SchemaPlan::Decimal(plan) => {
            return plan.validate(
                heap,
                input,
                ModelOptions {
                    strict,
                    ..ModelOptions::default()
                },
            );
        }
    };
    if any {
        return Ok(Ok(input.clone()));
    }
    let projected = project(heap, input, Projection::Validation)?;
    Ok(match plan.validate_with_strict(&projected, strict) {
        Ok(result)
            if matches!(
                input,
                Value::None | Value::Unicode(_) | Value::Bool(_) | Value::Int(_) | Value::Float(_)
            ) && result == projected =>
        {
            Ok(input.clone())
        }
        Ok(result) => Ok(materialize(heap, &result)?),
        Err(errors) => Err(validation_lines(errors)),
    })
}

fn validate_python(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let _phase = heap.request_phase(crate::RequestPhase::Validation);
    let args = parse_arguments(
        &call,
        "SchemaValidator.validate_python",
        VALIDATOR_ARGUMENTS,
        1,
        1,
    )?;
    let compiled = compiled(heap, env)?;
    validate_options(&compiled.plan, &args[1..])?;
    let input = args[0].as_ref().expect("required input");
    let result = match compiled.factory_for_input(input) {
        Some(factory) => factory.build_value(heap, &compiled.plan, &args)?,
        None => validated_python(heap, &compiled.plan, &args)?,
    };
    match result {
        Ok(result) => Ok(result),
        Err(errors) => raise_validation_error(heap, &compiled, errors, None),
    }
}

fn isinstance_python(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let args = parse_arguments(
        &call,
        "SchemaValidator.isinstance_python",
        VALIDATOR_ARGUMENTS,
        1,
        1,
    )?;
    let compiled = compiled(heap, env)?;
    validate_options(&compiled.plan, &args[1..])?;
    let input = args[0].as_ref().expect("required input");
    if let Some(factory) = compiled.factory_for_input(input) {
        let result = factory.build_value(heap, &compiled.plan, &args)?;
        return Ok(Value::Bool(result.is_ok()));
    }
    let valid = match &compiled.plan {
        SchemaPlan::Primitive { any: true, .. } => true,
        SchemaPlan::Primitive { plan, any: false } => {
            let projected = project(heap, input, Projection::Validation)?;
            plan.validate_with_strict(&projected, boolean_arg(&args[1]))
                .is_ok()
        }
        SchemaPlan::Model(_) | SchemaPlan::Decimal(_) => {
            validated_python(heap, &compiled.plan, &args)?.is_ok()
        }
    };
    Ok(Value::Bool(valid))
}

fn validate_json(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let _phase = heap.request_phase(crate::RequestPhase::Validation);
    let args = parse_arguments(
        &call,
        "SchemaValidator.validate_json",
        VALIDATOR_ARGUMENTS,
        1,
        1,
    )?;
    let compiled = compiled(heap, env)?;
    validate_options(&compiled.plan, &args[1..])?;
    let input = args[0].as_ref().expect("required input");
    let bytes = json::input_bytes(heap, input)?;
    let raw = match serde_json::from_slice(&bytes) {
        Ok(value) => value,
        Err(error) => {
            let error = error.to_string();
            return raise_validation_error(
                heap,
                &compiled,
                vec![
                    LineError {
                        kind: "json_invalid".into(),
                        loc: Vec::new(),
                        msg: format!("Invalid JSON: {error}"),
                        input: Json::String(String::from_utf8_lossy(&bytes).into_owned()),
                        ctx: Some(serde_json::json!({"error": error})),
                    }
                    .into(),
                ],
                Some(input.clone()),
            );
        }
    };
    let strict = boolean_arg(&args[1]);
    let result = match &compiled.plan {
        SchemaPlan::Primitive { plan, .. } => match plan.validate_with_strict(&raw, strict) {
            Ok(value) => Ok(materialize(heap, &value)?),
            Err(errors) => Err(validation_lines(errors)),
        },
        SchemaPlan::Model(plan) => {
            let value = heap.root(materialize(heap, &raw)?)?;
            let options = ModelOptions {
                strict,
                by_alias: boolean_arg(&args[7]),
                by_name: boolean_arg(&args[8]),
                from_attributes: None,
                json: true,
            };
            plan.validate(
                heap,
                &value.get()?,
                options,
                args[5].as_ref().filter(|value| **value != Value::None),
                args[4].clone().unwrap_or(Value::None),
            )?
        }
        SchemaPlan::Decimal(plan) => {
            let value = heap.root(materialize(heap, &raw)?)?;
            plan.validate(
                heap,
                &value.get()?,
                ModelOptions {
                    strict,
                    json: true,
                    ..ModelOptions::default()
                },
            )?
        }
    };
    match result {
        Ok(result) => Ok(result),
        Err(errors) => raise_validation_error(heap, &compiled, errors, None),
    }
}

fn get_default_value(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let mut args = parse_arguments(
        &call,
        "SchemaValidator.get_default_value",
        &["strict", "context"],
        0,
        0,
    )?;
    let schema = compiled(heap, env)?;
    let value = if let Some(factory) = &schema.default_factory {
        reject_options(&args, |index, value| index == 1 || matches!(value, Value::None | Value::Bool(_)))?;
        let mut validation = vec![None; VALIDATOR_ARGUMENTS.len()];
        validation[1] = args[0].take();
        validation[4] = args[1].take();
        match factory.build_value(heap, &schema.plan, &validation)? {
            Ok(value) => value,
            Err(errors) => return raise_validation_error(heap, &schema, errors, None),
        }
    } else {
        reject_options(&args, |index, value| {
            *value == Value::None || (index == 0 && *value == Value::Bool(true))
        })?;
        let SchemaPlan::Primitive { plan, .. } = &schema.plan else {
            return Ok(Value::None);
        };
        let Some(value) = plan.default_value() else {
            return Ok(Value::None);
        };
        materialize(heap, value)?
    };
    let _value = heap.root(value.clone())?;
    let module = heap.import_module(MODULE)?;
    let some = module_export(
        heap,
        module.get()?.object().expect("pydantic-core module"),
        "Some",
    )?;
    allocate(heap, some, PydanticObject::Some(value))
}

const SERIAL_OPTIONS: &[&str] = &[
    "include",
    "exclude",
    "by_alias",
    "exclude_unset",
    "exclude_defaults",
    "exclude_none",
    "exclude_computed_fields",
    "round_trip",
    "warnings",
    "fallback",
    "serialize_as_any",
    "polymorphic_serialization",
    "context",
];

#[derive(Clone, Copy, Debug)]
pub(crate) struct SerializationOptions {
    pub json: bool,
    pub by_alias: Option<bool>,
    pub exclude_none: bool,
    pub polymorphic_serialization: Option<bool>,
}

pub(super) struct SerializationSession {
    pub options: SerializationOptions,
    active_subtypes: RefCell<Vec<(ObjectHandle, ObjectHandle)>>,
}

impl SerializationSession {
    pub(super) fn serialize_subtype(
        &self,
        heap: &mut Heap,
        value: &Value,
    ) -> RuntimeResult<Option<Value>> {
        let Some(mut serializer) =
            optional_serialization_attr(heap, value.clone(), "__pydantic_serializer__")?
        else {
            return Ok(None);
        };
        let class = heap.cached_native_class(SERIALIZER_CLASS)?.ok_or_else(|| {
            RuntimeError::TypeError("native SchemaSerializer class is unavailable".into())
        })?;
        if heap.type_of(&serializer.get()?)? != class
            && let Some(rebuild) = optional_serialization_attr(heap, serializer.get()?, "rebuild")?
        {
            let mut args = CallArgs::default();
            args.keyword("parent_namespace_depth", Value::from(0));
            let rebuilt = heap.call_value(rebuild.get()?, args)?;
            if rebuilt.get()? != Value::None {
                serializer = rebuilt;
            }
        }
        let target = serializer.get()?;
        let actual = heap.type_of(&target)?;
        if actual != class {
            return Err(RuntimeError::TypeError(format!(
                "'{}' object is not an instance of 'SchemaSerializer'",
                heap.type_metadata(actual)?.name,
            )));
        }
        let handle = target.object().expect("native serializer instance");
        let object = value.object().ok_or_else(|| {
            RuntimeError::TypeError("polymorphic serialization requires a model instance".into())
        })?;
        let Some(NativeInstancePayload::Pydantic(payload)) = heap.native_instance_payload(handle)?
        else {
            return Err(RuntimeError::TypeError("expected native serializer data".into()));
        };
        let PydanticObject::Schema(schema) = &*payload else {
            return Err(RuntimeError::TypeError("expected native serializer data".into()));
        };
        let tag = (handle, object);
        {
            let mut active = self.active_subtypes.borrow_mut();
            if active.len() >= super::model_graph::MAX_REFERENCE_DEPTH || active.contains(&tag) {
                return Err(RuntimeError::ValueError(
                    "Circular reference detected (id repeated)".into(),
                ));
            }
            active.push(tag);
        }
        let result = self.serialize(heap, schema, value);
        self.active_subtypes.borrow_mut().pop();
        result.map(Some)
    }

    fn serialize(
        &self,
        heap: &mut Heap,
        schema: &CompiledSchema,
        input: &Value,
    ) -> RuntimeResult<Value> {
        let options = self.options;
        let outer = schema.default_factory.as_ref().and_then(|factory| factory.serialization.as_ref());
        for serialization in [outer, schema.serialization.as_ref()].into_iter().flatten() {
            if let Some(value) = serialization.apply(heap, input, options)? {
                return if options.json {
                    let _root = heap.root(value.clone())?;
                    materialize(heap, &project(heap, &value, Projection::Serialization)?)
                } else {
                    Ok(value)
                };
            }
        }
        let (plan, any) = match &schema.plan {
            SchemaPlan::Primitive { plan, any } => (plan, *any),
            SchemaPlan::Model(plan) => return plan.serialize(heap, input, self),
            SchemaPlan::Decimal(plan) => return plan.serialize(heap, input, options.json),
        };
        if any && !options.json {
            return Ok(input.clone());
        }
        let raw = project(heap, input, Projection::Serialization)?;
        let result = plan
            .serialize_value_with_exclude_none(&raw, options.exclude_none)
            .map_err(RuntimeError::ValueError)?;
        materialize(heap, &result)
    }
}

fn optional_serialization_attr(
    heap: &mut Heap,
    value: Value,
    name: &str,
) -> RuntimeResult<Option<RootGuard>> {
    match heap.get_attribute(value, name) {
        Ok(value) => Ok(Some(value)),
        Err(error) if heap.import_attribute_missing(&error)? => Ok(None),
        Err(error) => Err(error),
    }
}

fn prepare_serialization(
    heap: &Heap,
    env: Option<ObjectHandle>,
    options: &[Option<Value>],
    json: bool,
) -> RuntimeResult<(Rc<CompiledSchema>, SerializationSession)> {
    let polymorphic_serialization = match &options[11] {
        None | Some(Value::None) => None,
        Some(Value::Bool(flag)) => Some(*flag),
        Some(other) => {
            return Err(RuntimeError::TypeError(format!(
                "'{}' object is not an instance of 'bool'",
                heap.type_metadata(heap.type_of(other)?)?.name,
            )));
        }
    };
    reject_options(options, |i, value| match i {
        2 => matches!(value, Value::None | Value::Bool(_)),
        5 => matches!(value, Value::Bool(_)),
        3 | 4 | 6 | 7 | 10 => *value == Value::Bool(false),
        8 => {
            matches!(value, Value::Bool(_))
                || *value == Value::from("warn")
                || *value == Value::from("none")
        }
        11 => true,
        _ => *value == Value::None,
    })?;
    let schema = compiled(heap, env)?;
    let by_alias = match options[2] {
        Some(Value::Bool(value)) => Some(value),
        _ => None,
    };
    let session = SerializationSession {
        options: SerializationOptions {
            json,
            by_alias,
            exclude_none: matches!(options[5], Some(Value::Bool(true))),
            polymorphic_serialization,
        },
        active_subtypes: RefCell::default(),
    };
    Ok((schema, session))
}

fn serialize_python(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let _phase = heap.request_phase(crate::RequestPhase::Serialization);
    let names: Vec<_> = ["value", "mode"]
        .into_iter()
        .chain(SERIAL_OPTIONS.iter().copied())
        .collect();
    let args = parse_arguments(&call, "SchemaSerializer.to_python", &names, 1, 1)?;
    let json = match args[1].as_ref() {
        Some(value) if *value == Value::from("json") => true,
        None | Some(Value::None) => false,
        Some(value) if *value == Value::from("python") => false,
        _ => return Err(RuntimeError::Unsupported("native serializer mode")),
    };
    let (schema, session) = prepare_serialization(heap, env, &args[2..], json)?;
    session.serialize(heap, &schema, args[0].as_ref().expect("required value"))
}

fn serialize_json(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let _phase = heap.request_phase(crate::RequestPhase::Serialization);
    let names: Vec<_> = ["value", "indent", "ensure_ascii"]
        .into_iter()
        .chain(SERIAL_OPTIONS.iter().copied())
        .collect();
    let args = parse_arguments(&call, "SchemaSerializer.to_json", &names, 1, 1)?;
    if args[2]
        .as_ref()
        .is_some_and(|value| *value != Value::Bool(false))
    {
        return Err(RuntimeError::Unsupported("pydantic-core JSON ensure_ascii"));
    }
    let (schema, session) = prepare_serialization(heap, env, &args[3..], true)?;
    let input = args[0].as_ref().expect("required value");
    let direct = if schema.serialization.is_none() && schema.default_factory.is_none()
        && let SchemaPlan::Model(model) = &schema.plan
    {
        model.direct_json(heap, input, &session)?
    } else {
        None
    };
    let value = match direct {
        Some(value) => value,
        None => {
            let value = session.serialize(heap, &schema, input)?;
            let _root = heap.root_object(&value)?;
            project(heap, &value, Projection::Serialization)?
        }
    };
    Ok(Value::from(
        json::dump(&value, args[1].as_ref())?.into_bytes(),
    ))
}

fn raise_validation_error(
    heap: &Heap,
    schema: &CompiledSchema,
    errors: Vec<NativeLineError>,
    original_input: Option<Value>,
) -> RuntimeResult<Value> {
    raise_lines(heap, schema.validation_error, &schema.title, schema.hide_input, errors, original_input)
}

pub(super) fn raise_callback_validation_error(
    heap: &Heap,
    class: ObjectHandle,
    errors: Vec<NativeLineError>,
) -> RuntimeResult<Value> {
    raise_lines(heap, class, "ValidatorCallable", false, errors, None)
}

fn raise_lines(
    heap: &Heap,
    class: ObjectHandle,
    title: &str,
    hide_input: bool,
    errors: Vec<NativeLineError>,
    original_input: Option<Value>,
) -> RuntimeResult<Value> {
    let details = if errors.iter().any(|error| error.original.is_some()) {
        let roots = errors
            .iter()
            .map(|error| match &error.original {
                Some((input, context)) => {
                    let entry =
                        heap.tuple(vec![input.get()?, context.get()?, Value::Bool(error.custom)])?;
                    heap.root(Value::Object(entry))
                }
                None => heap.root(Value::None),
            })
            .collect::<RuntimeResult<Vec<_>>>()?;
        let tuple = heap.tuple(
            roots
                .iter()
                .map(RootGuard::get)
                .collect::<RuntimeResult<Vec<_>>>()?,
        )?;
        Some(heap.root(Value::Object(tuple))?)
    } else {
        None
    };
    let lines = errors
        .into_iter()
        .map(|error| error.line)
        .collect::<Vec<_>>();
    let exception = validation_error(
        heap,
        class,
        title,
        &lines,
        hide_input,
        original_input,
        details.as_ref().map(RootGuard::get).transpose()?,
    )?;
    Err(heap.raise(exception)?)
}

fn validation_error(
    heap: &Heap,
    class: ObjectHandle,
    title: &str,
    lines: &[LineError],
    hide_input: bool,
    original_input: Option<Value>,
    details: Option<Value>,
) -> RuntimeResult<ObjectHandle> {
    let error = heap.exception_of(class, Vec::new(), None)?;
    let _error = heap.root(Value::Object(error))?;
    let lines = serde_json::to_string(lines)
        .map_err(|error| RuntimeError::ValueError(error.to_string()))?;
    let data = heap.tuple(vec![
        Value::from(title),
        Value::from(lines),
        Value::Bool(hide_input),
        original_input.unwrap_or(Value::None),
        details.unwrap_or(Value::None),
    ])?;
    heap.store_pydantic_error_data(error, Value::Object(data))?;
    Ok(error)
}

pub(super) fn invalid_input(
    heap: &Heap,
    module: ObjectHandle,
    title: &str,
    kind: &str,
    message: String,
    input: Value,
    context: Option<Json>,
) -> RuntimeResult<Value> {
    let class = module_export(heap, module, "ValidationError")?;
    let projected = project(heap, &input, Projection::Validation).unwrap_or(Json::Null);
    let error = LineError {
        kind: kind.into(),
        loc: Vec::new(),
        msg: message,
        input: projected,
        ctx: context,
    };
    let error = validation_error(heap, class, title, &[error], false, Some(input), None)?;
    Err(heap.raise(error)?)
}

struct ValidationData {
    title: String,
    lines: Vec<LineError>,
    hide_input: bool,
    input: Value,
    details: Vec<Value>,
}

struct ExplicitLine {
    input: Value,
    context: Value,
    custom: bool,
}

impl ValidationData {
    fn explicit_line(&self, heap: &Heap, i: usize) -> RuntimeResult<Option<ExplicitLine>> {
        let Some(detail) = self.details.get(i).and_then(Value::object) else {
            return Ok(None);
        };
        let values = heap.tuple_items(detail)?;
        let [input, context, Value::Bool(custom)] = values.as_slice() else {
            return Err(RuntimeError::TypeError(
                "invalid native error line details".into(),
            ));
        };
        Ok(Some(ExplicitLine {
            input: input.clone(),
            context: context.clone(),
            custom: *custom,
        }))
    }
}

fn error_data(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<ValidationData> {
    error_data_for(heap, receiver(heap, env)?)
}

fn error_data_for(heap: &Heap, error: ObjectHandle) -> RuntimeResult<ValidationData> {
    let data = heap.exception_info(error)?.value;
    let object = data
        .object()
        .ok_or_else(|| RuntimeError::TypeError("missing native ValidationError data".into()))?;
    let values = heap.tuple_items(object)?;
    let [
        Value::Unicode(title),
        Value::Unicode(lines),
        Value::Bool(hide_input),
        input,
        details,
    ] = values.as_slice()
    else {
        return Err(RuntimeError::TypeError(
            "invalid native ValidationError data".into(),
        ));
    };
    let lines =
        serde_json::from_str(lines).map_err(|error| RuntimeError::ValueError(error.to_string()))?;
    let details = match details.object() {
        Some(object) => heap.tuple_items(object)?,
        None => Vec::new(),
    };
    Ok(ValidationData {
        title: title.to_string(),
        lines,
        hide_input: *hide_input,
        input: input.clone(),
        details,
    })
}

pub(super) fn unpack_callback_validation_error(heap: &Heap, error: ObjectHandle) -> RuntimeResult<Vec<NativeLineError>> {
    let _error = heap.root(Value::Object(error))?;
    let data = error_data_for(heap, error)?;
    let mut result = Vec::with_capacity(data.lines.len());
    for (index, line) in data.lines.iter().cloned().enumerate() {
        let mut native = NativeLineError::from(line);
        if let Some(explicit) = data.explicit_line(heap, index)? {
            native = native.with_original(heap, explicit.input, explicit.context)?;
            native.custom = explicit.custom;
        } else if data.input != Value::None {
            let context = native.line.ctx.as_ref()
                .map(|ctx| materialize(heap, ctx)).transpose()?.unwrap_or(Value::None);
            native = native.with_original(heap, data.input.clone(), context)?;
        }
        result.push(native);
    }
    heap.clear_exception(error)?;
    Ok(result)
}

fn validate_error_new(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let (class, call) = constructor_arguments(call)?;
    let args = parse_arguments(
        &call,
        "ValidationError",
        &["title", "line_errors", "input_type", "hide_input"],
        4,
        2,
    )?;
    let title = heap
        .native_unicode(args[0].as_ref().expect("required title"))?
        .ok_or_else(|| RuntimeError::TypeError("ValidationError title must be a string".into()))?;
    let lines = args[1]
        .as_ref()
        .expect("required errors")
        .object()
        .ok_or_else(|| {
            RuntimeError::TypeError("ValidationError line_errors must be a list".into())
        })?;
    if !heap.list_items(lines)?.is_empty() {
        return Err(RuntimeError::Unsupported(
            "direct ValidationError construction with nonempty raw line errors",
        ));
    }
    let hide_input = args[3].as_ref() == Some(&Value::Bool(true));
    Ok(Value::Object(validation_error(
        heap,
        class,
        &title,
        &[],
        hide_input,
        None,
        None,
    )?))
}

fn from_exception_data(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let (class, call) = constructor_arguments(call)?;
    let module =
        env.ok_or_else(|| RuntimeError::TypeError("missing pydantic-core module".into()))?;
    let args = parse_arguments(
        &call,
        "ValidationError.from_exception_data",
        &["title", "line_errors", "input_type", "hide_input"],
        4,
        2,
    )?;
    let title = heap
        .native_unicode(args[0].as_ref().expect("required title"))?
        .ok_or_else(|| RuntimeError::TypeError("ValidationError title must be a string".into()))?;
    let raw_errors = args[1].as_ref().and_then(Value::object).ok_or_else(|| {
        RuntimeError::TypeError("ValidationError line_errors must be a list".into())
    })?;
    let json_input = match args[2].as_ref() {
        None => false,
        Some(value) if *value == Value::from("python") => false,
        Some(value) if *value == Value::from("json") => true,
        _ => {
            return Err(RuntimeError::ValueError(
                "Invalid error mode. Should be 'python' or 'json'.".into(),
            ));
        }
    };
    let hide_input = args[3].as_ref() == Some(&Value::Bool(true));
    let custom_class = module_export(heap, module, "PydanticCustomError")?;
    let mut lines = Vec::new();
    let mut details = Vec::new();
    for data in heap.list_items(raw_errors)? {
        let (line, detail) = explicit_error_line(heap, data, json_input, custom_class)?;
        lines.push(line);
        let cell = heap.tuple(vec![
            detail.input,
            detail.context,
            Value::Bool(detail.custom),
        ])?;
        details.push(heap.root(Value::Object(cell))?);
    }
    let details = heap.tuple(
        details
            .iter()
            .map(RootGuard::get)
            .collect::<RuntimeResult<Vec<_>>>()?,
    )?;
    let _details = heap.root(Value::Object(details))?;
    Ok(Value::Object(validation_error(
        heap,
        class,
        &title,
        &lines,
        hide_input,
        None,
        Some(Value::Object(details)),
    )?))
}

fn explicit_error_line(
    heap: &mut Heap,
    value: Value,
    json_input: bool,
    custom_class: ObjectHandle,
) -> RuntimeResult<(LineError, ExplicitLine)> {
    let item = value
        .object()
        .filter(|handle| heap.kind(*handle).ok() == Some(ObjectKind::Dict))
        .ok_or_else(|| RuntimeError::TypeError("error line must be a dictionary".into()))?;
    let get = |key| heap.dict_get(item, &Value::from(key));
    let error_type = get("type")?.ok_or_else(|| RuntimeError::KeyError("type".into()))?;
    let input = get("input")?.unwrap_or(Value::None);
    let location = match get("loc")? {
        None => Vec::new(),
        Some(Value::Object(handle)) if heap.kind(handle)? == ObjectKind::List => {
            heap.list_items(handle)?
        }
        Some(Value::Object(handle)) if heap.kind(handle)? == ObjectKind::Tuple => {
            heap.tuple_items(handle)?
        }
        _ => {
            return Err(RuntimeError::TypeError(
                "Location must be a list or tuple of strings and ints".into(),
            ));
        }
    };
    let loc = location
        .iter()
        .map(|value| {
            if let Value::Int(value) = value {
                Ok(pyrustc_web_compat_core::bigint_json(value))
            } else {
                string_value(heap, value).map(Json::String)
            }
        })
        .collect::<RuntimeResult<Vec<_>>>()?;
    let (kind, msg, context, custom) = if let Some(kind) = heap.native_unicode(&error_type)? {
        let context = super::errors::optional_context(heap, get("ctx")?.as_ref())?;
        let template = super::errors::known_template(heap, &kind, &context)?;
        let template = match (json_input, kind.as_ref()) {
            (true, "dict_type") => "Input should be an object".into(),
            (true, "list_type") => "Input should be a valid array".into(),
            _ => template,
        };
        let message = super::errors::render_message(heap, &Value::from(template), &context)?;
        (kind.to_string(), message, context, false)
    } else if heap.is_subclass(heap.type_of(&error_type)?, custom_class)? {
        let kind = heap.get_attribute(error_type.clone(), "type")?;
        let context = heap.get_attribute(error_type.clone(), "context")?;
        let message = heap.get_attribute(error_type, "message")?;
        let message = heap.call_value(message.get()?, CallArgs::default())?;
        (
            string_value(heap, &kind.get()?)?,
            string_value(heap, &message.get()?)?,
            context.get()?,
            true,
        )
    } else {
        return Err(RuntimeError::TypeError(
            "type should be a str or PydanticCustomError".into(),
        ));
    };
    let line = LineError {
        kind,
        msg,
        loc,
        input: Json::Null,
        ctx: None,
    };
    Ok((
        line,
        ExplicitLine {
            input,
            context,
            custom,
        },
    ))
}

fn error_title(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::from(error_data(heap, env)?.title))
}

fn error_count(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    parse_arguments(&call, "ValidationError.error_count", &[], 0, 0)?;
    Ok(Value::Int(error_data(heap, env)?.lines.len().into()))
}

fn error_url(kind: &str) -> String {
    format!("https://errors.pydantic.dev/2.14/v/{kind}")
}

fn error_object(
    line: LineError,
    include_url: bool,
    include_context: bool,
    include_input: bool,
) -> Json {
    let url = include_url.then(|| error_url(&line.kind));
    let mut object = Map::from_iter([
        ("type".into(), Json::String(line.kind)),
        ("loc".into(), Json::Array(line.loc)),
        ("msg".into(), Json::String(line.msg)),
    ]);
    if include_input {
        object.insert("input".into(), line.input);
    }
    if let Some(context) = line.ctx.filter(|_| include_context) {
        object.insert("ctx".into(), context);
    }
    if let Some(url) = url {
        object.insert("url".into(), Json::String(url));
    }
    Json::Object(object)
}

fn error_flags(values: &[Option<Value>]) -> RuntimeResult<(bool, bool, bool)> {
    let mut flags = [true; 3];
    for (flag, value) in flags.iter_mut().zip(values) {
        if let Some(value) = value {
            match value {
                Value::Bool(value) => *flag = *value,
                _ => {
                    return Err(RuntimeError::TypeError(
                        "ValidationError output flags must be booleans".into(),
                    ));
                }
            }
        }
    }
    Ok((flags[0], flags[1], flags[2]))
}

fn errors(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let args = parse_arguments(
        &call,
        "ValidationError.errors",
        &["include_url", "include_context", "include_input"],
        0,
        0,
    )?;
    let (url, context, include_input) = error_flags(&args)?;
    let data = error_data(heap, env)?;
    let result = heap.list(Vec::with_capacity(data.lines.len()))?;
    let _result = heap.root(Value::Object(result))?;
    for (i, error) in data.lines.iter().cloned().enumerate() {
        let explicit = data.explicit_line(heap, i)?;
        let url = url && !explicit.as_ref().is_some_and(|detail| detail.custom);
        let error_url = url.then(|| error_url(&error.kind));
        let item = materialize(heap, &error_object(error, false, context, include_input))?;
        let item = item.object().expect("error dictionary");
        let _item = heap.root(Value::Object(item))?;
        let loc_key = Value::from("loc");
        let loc_list = heap
            .dict_get(item, &loc_key)?
            .and_then(|value| value.object())
            .expect("error location list");
        let loc = heap.tuple(heap.list_items(loc_list)?)?;
        heap.dict_set(item, loc_key, Value::Object(loc))?;
        if let Some(detail) = explicit {
            if include_input {
                heap.dict_set(item, Value::from("input"), detail.input)?;
            }
            if context && detail.context != Value::None {
                heap.dict_set(item, Value::from("ctx"), detail.context)?;
            }
        } else if include_input && data.input != Value::None {
            heap.dict_set(item, Value::from("input"), data.input.clone())?;
        }
        if let Some(url) = error_url {
            heap.dict_set(item, Value::from("url"), Value::from(url))?;
        }
        heap.list_append(result, Value::Object(item))?;
    }
    Ok(Value::Object(result))
}

fn errors_json(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let args = parse_arguments(
        &call,
        "ValidationError.json",
        &["indent", "include_url", "include_context", "include_input"],
        0,
        0,
    )?;
    let (url, context, input) = error_flags(&args[1..])?;
    let data = error_data(heap, env)?;
    let mut rendered = Vec::with_capacity(data.lines.len());
    for (i, mut line) in data.lines.iter().cloned().enumerate() {
        let explicit = data.explicit_line(heap, i)?;
        let url = url && !explicit.as_ref().is_some_and(|detail| detail.custom);
        if let Some(detail) = explicit {
            if input {
                line.input = project(heap, &detail.input, Projection::Serialization)?;
            }
            if context && detail.context != Value::None {
                line.ctx = Some(validation_context_json(heap, &detail.context)?);
            }
        }
        rendered.push(error_object(line, url, context, input));
    }
    let rendered = Json::Array(rendered);
    Ok(Value::from(json::dump(&rendered, args[0].as_ref())?))
}

fn validation_context_json(heap: &Heap, context: &Value) -> RuntimeResult<Json> {
    let object = context
        .object()
        .ok_or_else(|| RuntimeError::TypeError("validation context must be a dictionary".into()))?;
    let mut encoded = Map::new();
    for (key, value) in heap.dict_items(object)? {
        let name = heap.native_unicode(&key)?.ok_or_else(|| {
            RuntimeError::TypeError("validation context key must be a string".into())
        })?;
        let value = match value.object() {
            Some(object) if heap.kind(object)? == ObjectKind::Exception => {
                Json::String(string_value(heap, &value)?)
            }
            _ => project(heap, &value, Projection::Serialization)?,
        };
        encoded.insert(name.to_string(), value);
    }
    Ok(Json::Object(encoded))
}

fn error_display(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let data = error_data(heap, env)?;
    let suffix = if data.lines.len() == 1 { "" } else { "s" };
    let mut output = format!(
        "{} validation error{suffix} for {}",
        data.lines.len(),
        data.title
    );
    for (i, line) in data.lines.iter().enumerate() {
        let explicit = data.explicit_line(heap, i)?;
        output.push('\n');
        if !line.loc.is_empty() {
            output.push_str(
                &line
                    .loc
                    .iter()
                    .map(|part| {
                        part.as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| part.to_string())
                    })
                    .collect::<Vec<_>>()
                    .join("."),
            );
            output.push('\n');
        }
        output.push_str(&format!("  {} [type={}", line.msg, line.kind));
        if !data.hide_input {
            let value = if let Some(detail) = &explicit {
                detail.input.clone()
            } else if data.input != Value::None {
                data.input.clone()
            } else {
                materialize(heap, &line.input)?
            };
            let _value = heap.root(value.clone())?;
            let repr = representation_value(heap, &value)?;
            let name = heap.type_metadata(heap.type_of(&value)?)?.name;
            output.push_str(&format!(", input_value={repr}, input_type={name}"));
        }
        output.push(']');
        if !explicit.as_ref().is_some_and(|detail| detail.custom) {
            output.push_str(&format!(
                "\n    For further information visit {}",
                error_url(&line.kind)
            ));
        }
    }
    Ok(Value::from(output))
}

fn schema_error_repr(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let info = heap.exception_info(receiver(heap, env)?)?;
    Ok(Value::from(format!("SchemaError({:?})", info.message)))
}

fn no_schema_errors(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    Ok(Value::Object(heap.list(Vec::new())?))
}

fn no_schema_error_count(
    _: &mut Heap,
    _: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    Ok(Value::from(0_i64))
}

pub(super) fn initialize(heap: &Heap, module: ObjectHandle) -> RuntimeResult<()> {
    let validator = class(
        heap,
        module,
        "SchemaValidator",
        BuiltinType::Object,
        Some(schema_new),
    )?;
    install_getter(heap, validator, "title", schema_title_get)?;
    install_methods(
        heap,
        validator,
        &[
            ("validate_python", validate_python),
            ("validate_json", validate_json),
            ("isinstance_python", isinstance_python),
            ("get_default_value", get_default_value),
        ],
    )?;
    let serializer = class(
        heap,
        module,
        "SchemaSerializer",
        BuiltinType::Object,
        Some(serializer_new),
    )?;
    heap.cache_native_class(SERIALIZER_CLASS, serializer)?;
    install_methods(
        heap,
        serializer,
        &[("to_python", serialize_python), ("to_json", serialize_json)],
    )?;
    let schema_error = class(heap, module, "SchemaError", BuiltinType::Exception, None)?;
    install_methods(
        heap,
        schema_error,
        &[
            ("__repr__", schema_error_repr),
            ("errors", no_schema_errors),
            ("error_count", no_schema_error_count),
        ],
    )?;
    let validation_error = class(
        heap,
        module,
        "ValidationError",
        BuiltinType::ValueError,
        Some(validate_error_new),
    )?;
    install_getter(heap, validation_error, "title", error_title)?;
    let factory = native_function(heap, module, "from_exception_data", from_exception_data)?;
    let factory = heap.class_method(factory)?;
    heap.set_attr(
        validation_error,
        "from_exception_data",
        Value::Object(factory),
    )?;
    install_methods(
        heap,
        validation_error,
        &[
            ("errors", errors),
            ("json", errors_json),
            ("error_count", error_count),
            ("__str__", error_display),
            ("__repr__", error_display),
        ],
    )
}
