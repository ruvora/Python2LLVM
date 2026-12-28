use super::*;
use super::schema::SerializationOptions;
use pyrustc_web_compat_core::NativeSchema;

#[derive(Debug)]
enum WhenUsed {
    Always,
    UnlessNone,
    Json,
    JsonUnlessNone,
}

impl WhenUsed {
    fn applies(&self, json: bool, value: &Value) -> bool {
        match self {
            Self::Always => true,
            Self::UnlessNone => *value != Value::None,
            Self::Json => json,
            Self::JsonUnlessNone => json && *value != Value::None,
        }
    }
}

#[derive(Debug)]
enum Conversion {
    String,
    Call {
        function: Value,
        info: Option<ObjectHandle>,
        field: bool,
    },
}

pub(super) struct SerializationOverride {
    when_used: WhenUsed,
    conversion: Conversion,
    return_schema: Option<NativeSchema>,
}

impl SerializationOverride {
    pub(super) fn compile(heap: &Heap, module: ObjectHandle, spec: Value) -> RuntimeResult<Self> {
        Self::compile_at(heap, module, spec, false)
    }

    pub(super) fn compile_at(
        heap: &Heap,
        module: ObjectHandle,
        spec: Value,
        has_owner: bool,
    ) -> RuntimeResult<Self> {
        let object = spec.object().ok_or_else(|| {
            RuntimeError::TypeError("serializer schema must be a dictionary".into())
        })?;
        let get = |name| heap.dict_get(object, &Value::from(name));
        let schema_type = get("type")?
            .and_then(|value| match value {
                Value::Unicode(name) => Some(name),
                _ => None,
            })
            .ok_or_else(|| RuntimeError::TypeError("serializer schema type is missing".into()))?;
        let supported = match schema_type.as_ref() {
            "to-string" => &["type", "when_used"][..],
            "function-plain" => &[
                "type",
                "function",
                "info_arg",
                "is_field_serializer",
                "when_used",
                "return_schema",
            ],
            _ => {
                return Err(RuntimeError::Unsupported(
                    "pydantic-core custom serializer type",
                ));
            }
        };
        for (key, _) in heap.dict_items(object)? {
            if !heap
                .native_unicode(&key)?
                .is_some_and(|name| name.as_ref() == "metadata" || supported.contains(&name.as_ref()))
            {
                return Err(RuntimeError::Unsupported(
                    "pydantic-core custom serializer option",
                ));
            }
        }
        let default = if schema_type.as_ref() == "to-string" {
            "json-unless-none"
        } else {
            "always"
        };
        let when_used = get("when_used")?.unwrap_or_else(|| Value::from(default));
        let when_used = match heap.native_unicode(&when_used)?.as_deref() {
            Some("always") => WhenUsed::Always,
            Some("unless-none") => WhenUsed::UnlessNone,
            Some("json") => WhenUsed::Json,
            Some("json-unless-none") => WhenUsed::JsonUnlessNone,
            _ => {
                return Err(RuntimeError::ValueError(
                    "invalid CoreSchema serializer when_used".into(),
                ));
            }
        };
        let mut return_schema = None;
        let conversion = if schema_type.as_ref() == "to-string" {
            Conversion::String
        } else {
            let field = match get("is_field_serializer")? {
                None | Some(Value::Bool(false)) => false,
                Some(Value::Bool(true)) if has_owner => true,
                _ => {
                    return Err(RuntimeError::Unsupported(
                        "pydantic-core field serializer without model owner",
                    ));
                }
            };
            let function = get("function")?
                .ok_or_else(|| RuntimeError::TypeError("serializer function is missing".into()))?;
            let info = match get("info_arg")? {
                Some(Value::Bool(true)) => Some(module_export(heap, module, "SerializationInfo")?),
                None | Some(Value::Bool(false)) => None,
                _ => {
                    return Err(RuntimeError::TypeError(
                        "serializer info_arg must be a boolean".into(),
                    ));
                }
            };
            if let Some(schema) = get("return_schema")? {
                let raw = json::project_schema_option(heap, "return_schema", &schema)?;
                return_schema = Some(
                    NativeSchema::compile_for_python(&raw)
                        .map_err(|error| RuntimeError::ValueError(error.to_string()))?,
                );
            }
            Conversion::Call {
                function,
                info,
                field,
            }
        };
        Ok(Self {
            when_used,
            conversion,
            return_schema,
        })
    }

    pub(super) fn edges(&self) -> Vec<Value> {
        match &self.conversion {
            Conversion::String => Vec::new(),
            Conversion::Call { function, info, .. } => {
                let mut values = vec![function.clone()];
                values.extend(info.iter().copied().map(Value::Object));
                values
            }
        }
    }

    pub(super) fn apply(
        &self,
        heap: &mut Heap,
        value: &Value,
        options: SerializationOptions,
    ) -> RuntimeResult<Option<Value>> {
        self.apply_at(heap, value, options, None)
    }

    pub(super) fn apply_at(
        &self,
        heap: &mut Heap,
        value: &Value,
        options: SerializationOptions,
        owner: Option<(&Value, &str)>,
    ) -> RuntimeResult<Option<Value>> {
        if !self.when_used.applies(options.json, value) {
            return Ok(None);
        }
        let result = match &self.conversion {
            Conversion::String => string_result(heap, value)?,
            Conversion::Call {
                function,
                info,
                field,
            } => {
                let mut args = CallArgs::default();
                if *field {
                    let (instance, _) = owner.ok_or(RuntimeError::Unsupported(
                        "pydantic-core field serializer without instance",
                    ))?;
                    args.positional(instance.clone());
                }
                args.positional(value.clone());
                let _info = if let Some(class) = info {
                    let value = allocate(
                        heap,
                        *class,
                        PydanticObject::SerializationInfo {
                            options,
                            field_name: owner.filter(|_| *field).map(|(_, name)| name.to_owned()),
                        },
                    )?;
                    args.positional(value.clone());
                    Some(heap.root(value)?)
                } else {
                    None
                };
                heap.call_value(function.clone(), args)?.get()?
            }
        };
        let _result = heap.root(result.clone())?;
        let Some(schema) = &self.return_schema else {
            return Ok(Some(result));
        };
        let raw = json::project(heap, &result, json::Projection::Serialization)?;
        let rendered = schema
            .serialize_value(&raw)
            .map_err(RuntimeError::ValueError)?;
        if !options.json && raw == rendered {
            return Ok(Some(result));
        }
        json::materialize(heap, &rendered).map(Some)
    }
}

fn serialization_info(
    heap: &Heap,
    env: Option<ObjectHandle>,
) -> RuntimeResult<SerializationOptions> {
    match &*payload(heap, env)? {
        PydanticObject::SerializationInfo { options, .. } => Ok(*options),
        _ => Err(RuntimeError::TypeError("expected SerializationInfo".into())),
    }
}

fn mode(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let json = serialization_info(heap, env)?.json;
    Ok(Value::from(if json { "json" } else { "python" }))
}

fn mode_is_json(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    parse_arguments(&call, "SerializationInfo.mode_is_json", &[], 0, 0)?;
    Ok(Value::Bool(serialization_info(heap, env)?.json))
}

fn by_alias(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(serialization_info(heap, env)?
        .by_alias
        .map(Value::Bool)
        .unwrap_or(Value::None))
}

fn exclude_none(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::Bool(serialization_info(heap, env)?.exclude_none))
}

fn polymorphic_serialization(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    Ok(serialization_info(heap, env)?
        .polymorphic_serialization
        .map(Value::Bool)
        .unwrap_or(Value::None))
}

fn none(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::None)
}

fn disabled(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::Bool(false))
}

fn field_name(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    match &*payload(heap, env)? {
        PydanticObject::SerializationInfo {
            field_name: Some(name),
            ..
        } => Ok(Value::from(name.clone())),
        _ => Err(RuntimeError::AttributeMissing {
            object: receiver(heap, env)?,
            name: "field_name".into(),
        }),
    }
}

pub(super) fn initialize(heap: &Heap, module: ObjectHandle) -> RuntimeResult<()> {
    let info = class(heap, module, "SerializationInfo", BuiltinType::Object, None)?;
    install_getter(heap, info, "mode", mode)?;
    install_getter(heap, info, "by_alias", by_alias)?;
    install_getter(heap, info, "exclude_none", exclude_none)?;
    install_getter(heap, info, "polymorphic_serialization", polymorphic_serialization)?;
    install_getter(heap, info, "field_name", field_name)?;
    install_methods(heap, info, &[("mode_is_json", mode_is_json)])?;
    for key in ["include", "exclude", "context"] {
        install_getter(heap, info, key, none)?;
    }
    for key in [
        "exclude_unset",
        "exclude_defaults",
        "exclude_computed_fields",
        "round_trip",
        "serialize_as_any",
    ] {
        install_getter(heap, info, key, disabled)?;
    }
    Ok(())
}
