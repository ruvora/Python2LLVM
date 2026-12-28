//! Native instance-backed CoreSchema models. Primitive field plans share the
//! value engine, while class and factory references stay in the object heap.
use super::schema::{NativeLineError, NativeValidation};
use super::schema_serialization::SerializationOverride;
use super::url::UrlPlan;
use super::validator_callbacks::{CallbackPlan, callable_name};
use super::{json, *};
use model_collections::{CollectionPlan, managed_enum_default, managed_typed_dict};
use model_decimal::DecimalPlan;
use model_graph::{Exactness, GraphCompiler, Score, SerializationState, ValidationState};
use num_traits::ToPrimitive;
use pyrustc_web_compat_core::{LineError, NativeSchema};
use serde_json::{Map, Value as Json};
use std::collections::HashSet;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExtraBehavior {
    Ignore,
    Forbid,
    Allow,
}

#[derive(Clone, Copy, Default)]
pub(super) struct ModelOptions {
    pub strict: Option<bool>,
    pub by_alias: Option<bool>,
    pub by_name: Option<bool>,
    pub from_attributes: Option<bool>,
    pub json: bool,
}

#[derive(Clone, Copy)]
struct ModelConfig {
    extra: ExtraBehavior,
    strict: Option<bool>,
    by_alias: bool,
    by_name: bool,
    loc_by_alias: bool,
    serialize_by_alias: bool,
    validate_default: bool,
    from_attributes: bool,
    hide_input: bool,
}

impl Default for ModelConfig {
    fn default() -> Self {
        Self {
            extra: ExtraBehavior::Ignore,
            strict: None,
            by_alias: true,
            by_name: false,
            loc_by_alias: true,
            serialize_by_alias: false,
            validate_default: false,
            from_attributes: false,
            hide_input: false,
        }
    }
}

impl ModelConfig {
    fn compile(heap: &Heap, model: Option<Value>, outer: Option<&Value>) -> RuntimeResult<Self> {
        let mut config = Self::default();
        // Native model configuration belongs to this model. An explicit model
        // configuration takes precedence over the enclosing validator config.
        for source in [outer, model.as_ref()] {
            let Some(source) = source.filter(|value| **value != Value::None) else {
                continue;
            };
            for (key, value) in fields(heap, source)? {
                match key.as_str() {
                    "title" if heap.native_unicode(&value)?.is_some() => {}
                    "extra_fields_behavior" => {
                        config.extra = match heap.native_unicode(&value)?.as_deref() {
                            Some("ignore") => ExtraBehavior::Ignore,
                            Some("forbid") => ExtraBehavior::Forbid,
                            Some("allow") => ExtraBehavior::Allow,
                            _ => {
                                return Err(RuntimeError::ValueError(
                                    "invalid CoreConfig.extra_fields_behavior".into(),
                                ));
                            }
                        }
                    }
                    "strict" => config.strict = Some(boolean(&value, &key)?),
                    "validate_by_alias" => config.by_alias = boolean(&value, &key)?,
                    "validate_by_name" => config.by_name = boolean(&value, &key)?,
                    "loc_by_alias" => config.loc_by_alias = boolean(&value, &key)?,
                    "serialize_by_alias" => config.serialize_by_alias = boolean(&value, &key)?,
                    "validate_default" => config.validate_default = boolean(&value, &key)?,
                    "from_attributes" => config.from_attributes = boolean(&value, &key)?,
                    "hide_input_in_errors" => config.hide_input = boolean(&value, &key)?,
                    "revalidate_instances" if value == Value::from("never") => {}
                    // The serializer reads the node's own config below.
                    "polymorphic_serialization" => {}
                    _ => {
                        return Err(RuntimeError::ValueError(format!(
                            "unsupported CoreConfig option {key:?}"
                        )));
                    }
                }
            }
        }
        Ok(config)
    }
}

pub(super) enum FieldPlan {
    Any,
    Leaf {
        plan: NativeSchema,
        title: String,
    },
    Decimal(DecimalPlan),
    Url(UrlPlan),
    Callback(Box<CallbackPlan>),
    Collection(Box<CollectionPlan>),
    Model(Box<ModelPlan>),
    Nullable(Box<FieldPlan>),
    List {
        items: Box<FieldPlan>,
        strict: Option<bool>,
        min_length: Option<usize>,
        max_length: Option<usize>,
        omit: ObjectHandle,
    },
    Dictionary {
        keys: Box<FieldPlan>,
        values: Box<FieldPlan>,
        strict: Option<bool>,
    },
    Union {
        choices: Vec<(FieldPlan, Option<String>)>,
        smart: bool,
    },
    Reference(usize),
    After {
        inner: Box<FieldPlan>,
        function: Value,
        label: String,
    },
}

enum DefaultValue {
    Static(Json),
    ManagedEnum(Value),
    Factory(Value),
}

struct ModelField {
    name: String,
    validation_alias: Option<String>,
    serialization_alias: Option<String>,
    serialization_exclude: bool,
    plan: FieldPlan,
    serialization: Option<SerializationOverride>,
    default: Option<DefaultValue>,
    validate_default: bool,
}

pub(super) struct ModelPlan {
    class: ObjectHandle,
    polymorphic_serialization: bool,
    title: String,
    fields_label: String,
    config: ModelConfig,
    callback_config: Value,
    fields: Vec<ModelField>,
    distinct_output_aliases: bool,
}

/// Validated fields usually only become visible when the instance is published.
/// An info-aware validator can expose the live dictionary earlier. Once exposed,
/// subsequent field writes keep using that exact dictionary.
struct ValidatedFields<'a> {
    pending: Vec<(&'a str, Value, Option<RootGuard>)>,
    dictionary: Option<(ObjectHandle, RootGuard)>,
}

impl<'a> ValidatedFields<'a> {
    fn insert(&mut self, heap: &Heap, name: &'a str, value: Value) -> RuntimeResult<()> {
        if let Some((handle, _)) = &self.dictionary {
            return heap.dict_set(*handle, Value::from(name), value);
        }
        let root = heap.root_object(&value)?;
        self.pending.push((name, value, root));
        Ok(())
    }

    fn dictionary(&mut self, heap: &Heap) -> RuntimeResult<ObjectHandle> {
        if let Some((handle, _)) = &self.dictionary {
            return Ok(*handle);
        }
        let handle = heap.dict()?;
        let root = heap.root(Value::Object(handle))?;
        for (name, value, _pin) in self.pending.drain(..) {
            heap.dict_set(handle, Value::from(name), value)?;
        }
        self.dictionary = Some((handle, root));
        Ok(handle)
    }
}

pub(super) fn fields(heap: &Heap, value: &Value) -> RuntimeResult<Vec<(String, Value)>> {
    let object = value
        .object()
        .filter(|handle| heap.kind(*handle) == Ok(ObjectKind::Dict))
        .ok_or_else(|| RuntimeError::TypeError("CoreSchema expects a dictionary".into()))?;
    heap.dict_items(object)?
        .into_iter()
        .map(|(key, value)| {
            let name = heap.native_unicode(&key)?.ok_or_else(|| {
                RuntimeError::TypeError("CoreSchema dictionary key must be a string".into())
            })?;
            Ok((name.to_string(), value))
        })
        .collect()
}

pub(super) fn lookup<'a>(fields: &'a [(String, Value)], key: &str) -> Option<&'a Value> {
    fields
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value)
}

pub(super) fn required<'a>(fields: &'a [(String, Value)], key: &str) -> RuntimeResult<&'a Value> {
    lookup(fields, key)
        .ok_or_else(|| RuntimeError::ValueError(format!("CoreSchema missing {key:?}")))
}

pub(super) fn text(heap: &Heap, value: &Value, key: &str) -> RuntimeResult<String> {
    heap.native_unicode(value)?
        .map(|value| value.to_string())
        .ok_or_else(|| RuntimeError::TypeError(format!("CoreSchema {key:?} must be a string")))
}

fn boolean(value: &Value, key: &str) -> RuntimeResult<bool> {
    match value {
        Value::Bool(value) => Ok(*value),
        _ => Err(RuntimeError::TypeError(format!(
            "CoreSchema {key:?} must be a boolean"
        ))),
    }
}

fn list_length_option(
    heap: &Heap,
    record: &[(String, Value)],
    key: &str,
) -> RuntimeResult<Option<usize>> {
    lookup(record, key)
        .filter(|value| **value != Value::None)
        .map(|value| {
            heap.native_integer(value)?
                .and_then(|value| value.to_usize())
                .ok_or_else(|| {
                    RuntimeError::TypeError(format!(
                        "CoreSchema {key:?} must be a nonnegative native integer"
                    ))
                })
        })
        .transpose()
}

pub(super) fn allowed(fields: &[(String, Value)], keys: &[&str]) -> RuntimeResult<()> {
    for (key, _) in fields {
        if !keys.contains(&key.as_str()) {
            return Err(RuntimeError::ValueError(format!(
                "unsupported CoreSchema option {key:?}"
            )));
        }
    }
    Ok(())
}

impl ModelPlan {
    pub(super) fn compile(
        context: &mut GraphCompiler<'_>,
        raw: &Value,
        config: Option<&Value>,
        depth: usize,
    ) -> RuntimeResult<Self> {
        let heap = context.heap;
        if depth > 64 {
            return Err(RuntimeError::Unsupported(
                "pydantic model schema nesting exceeds 64",
            ));
        }
        let schema = fields(heap, raw)?;
        allowed(
            &schema,
            &[
                "type",
                "cls",
                "schema",
                "config",
                "custom_init",
                "root_model",
                "ref",
                "metadata",
            ],
        )?;
        for key in ["custom_init", "root_model"] {
            if lookup(&schema, key).is_some_and(|value| *value != Value::Bool(false)) {
                return Err(RuntimeError::ValueError(format!(
                    "unsupported model option {key:?}"
                )));
            }
        }
        let class = required(&schema, "cls")?
            .object()
            .filter(|class| heap.kind(*class) == Ok(ObjectKind::Type))
            .ok_or_else(|| RuntimeError::TypeError("model schema cls must be a class".into()))?;
        let title = if let Some(source) = config.filter(|source| **source != Value::None) {
            let options = fields(heap, source)?;
            lookup(&options, "title")
                .map(|value| text(heap, value, "title"))
                .transpose()?
        } else {
            None
        };
        let title = title.unwrap_or(heap.type_metadata(class)?.name);
        let source_config = lookup(&schema, "config").cloned();
        let polymorphic_serialization = if context.serializer_module.is_some() {
            match source_config.as_ref().filter(|value| **value != Value::None) {
                Some(config) => lookup(&fields(heap, config)?, "polymorphic_serialization")
                    .filter(|value| **value != Value::None)
                    .map(|value| boolean(value, "polymorphic_serialization"))
                    .transpose()?
                    .unwrap_or(false),
                None => false,
            }
        } else {
            false
        };
        let callback_config = source_config.clone().or_else(|| config.cloned()).unwrap_or(Value::None);
        let config = ModelConfig::compile(heap, source_config, config)?;
        let schema = fields(heap, required(&schema, "schema")?)?;
        allowed(
            &schema,
            &[
                "type",
                "fields",
                "model_name",
                "computed_fields",
                "metadata",
            ],
        )?;
        if text(heap, required(&schema, "type")?, "type")? != "model-fields" {
            return Err(RuntimeError::Unsupported(
                "native model requires model-fields",
            ));
        }
        if let Some(computed) = lookup(&schema, "computed_fields") {
            let computed = computed
                .object()
                .ok_or_else(|| RuntimeError::TypeError("computed_fields must be a list".into()))?;
            if !heap.list_items(computed)?.is_empty() {
                return Err(RuntimeError::Unsupported("native model computed fields"));
            }
        }
        let fields_label = lookup(&schema, "model_name")
            .map(|value| text(heap, value, "model_name"))
            .transpose()?
            .unwrap_or_else(|| "Model".into());
        let fields = fields(heap, required(&schema, "fields")?)?
            .into_iter()
            .map(|(name, raw)| ModelField::compile(context, name, raw, config, depth + 1))
            .collect::<RuntimeResult<Vec<_>>>()?;
        let mut output_names = HashSet::new();
        let distinct_output_aliases = fields
            .iter()
            .filter(|field| !field.serialization_exclude)
            .all(|field| output_names.insert(field.serialization_alias.as_deref().unwrap_or(&field.name)));
        Ok(Self {
            class,
            polymorphic_serialization,
            title,
            fields_label,
            config,
            callback_config,
            fields,
            distinct_output_aliases,
        })
    }

    pub(super) fn title(&self) -> &str {
        &self.title
    }
    pub(super) fn hide_input(&self) -> bool {
        self.config.hide_input
    }

    pub(super) fn edges(&self, output: &mut Vec<Value>) {
        output.extend([Value::Object(self.class), self.callback_config.clone()]);
        for field in &self.fields {
            if let Some(DefaultValue::Factory(value) | DefaultValue::ManagedEnum(value)) = &field.default {
                output.push(value.clone());
            }
            field.plan.edges(output);
            if let Some(serializer) = &field.serialization {
                output.extend(serializer.edges());
            }
        }
    }

    pub(super) fn validate(
        &self,
        heap: &mut Heap,
        input: &Value,
        state: &mut ValidationState<'_>,
        self_instance: Option<&Value>,
    ) -> NativeValidation {
        let options = state.options;
        let input_class = heap.type_of(input)?;
        if self_instance.is_none() && heap.is_subclass(input_class, self.class)? {
            return Ok(Ok(input.clone()));
        }
        state.score.exactness = state.score.exactness.min(Exactness::Strict);
        let input_dict = input
            .object()
            .filter(|handle| heap.kind(*handle) == Ok(ObjectKind::Dict));
        let from_attributes = !options.json
            && options
                .from_attributes
                .unwrap_or(self.config.from_attributes);
        if input_dict.is_none() {
            let module = heap.type_metadata(input_class)?.module;
            let object_with_attributes = input.object().is_some()
                && !matches!(module.as_str(), "builtins" | "datetime" | "collections");
            if !from_attributes || !object_with_attributes {
                let (kind, message, context) = if from_attributes {
                    (
                        "model_attributes_type",
                        "Input should be a valid dictionary or object to extract fields from"
                            .into(),
                        None,
                    )
                } else {
                    (
                        "model_type",
                        format!(
                            "Input should be a valid dictionary or instance of {}",
                            self.fields_label
                        ),
                        Some(serde_json::json!({"class_name":self.fields_label})),
                    )
                };
                return Ok(Err(vec![line(
                    kind,
                    &message,
                    Vec::new(),
                    json::project(heap, input, json::Projection::Validation).unwrap_or(Json::Null),
                    context,
                )]));
            }
        }
        let by_alias = options.by_alias.unwrap_or(self.config.by_alias);
        let by_name = options.by_name.unwrap_or(self.config.by_name);
        if !by_alias && !by_name {
            return Err(RuntimeError::ValueError(
                "At least one of by_alias or by_name must be true".into(),
            ));
        }
        let mut validated = ValidatedFields {
            pending: Vec::with_capacity(self.fields.len()),
            dictionary: None,
        };
        let extra = match self.config.extra {
            ExtraBehavior::Allow => Some(heap.root(Value::Object(heap.dict()?))?),
            _ => None,
        };
        let mut matched = HashSet::new();
        let mut provided = Vec::new();
        let mut errors = Vec::new();
        for field in &self.fields {
            let alias = field.validation_alias.as_deref().filter(|_| by_alias);
            let primary = alias.unwrap_or(&field.name);
            let (name, value) = match read_field(heap, input, input_dict, primary) {
                Ok(None) if alias.is_some() && by_name => (
                    field.name.as_str(),
                    read_field(heap, input, input_dict, &field.name),
                ),
                other => (primary, other),
            };
            let location = if self.config.loc_by_alias {
                name
            } else {
                &field.name
            };
            let value = match value {
                Ok(value) => value,
                Err(RuntimeError::Raised(error)) if input_dict.is_none() => {
                    let original = heap.root(Value::Object(error))?;
                    heap.clear_exception(error)?;
                    let label = heap.type_metadata(heap.type_of(&original.get()?)?)?.name;
                    let error = format!("{label}: {}", string_value(heap, &original.get()?)?);
                    let context = heap.root(json::materialize(
                        heap,
                        &serde_json::json!({"error":error}),
                    )?)?;
                    errors.push(
                        line(
                            "get_attribute_error",
                            &format!("Error extracting attribute: {error}"),
                            vec![Json::from(location)],
                            Json::Null,
                            None,
                        )
                        .with_original(
                            heap,
                            input.clone(),
                            context.get()?,
                        )?,
                    );
                    continue;
                }
                Err(error) => return Err(error),
            };
            let value = if let Some(value) = value {
                matched.insert(name.to_owned());
                provided.push(Value::from(field.name.clone()));
                self.validate_field(heap, field, &value, &mut validated, state)?
            } else if let Some(default) = &field.default {
                let value = match default {
                    DefaultValue::Static(value) => json::materialize(heap, value)?,
                    DefaultValue::ManagedEnum(value) => value.clone(),
                    DefaultValue::Factory(factory) => heap
                        .call_value(factory.clone(), CallArgs::default())?
                        .get()?,
                };
                let _value = heap.root_object(&value)?;
                if field.validate_default {
                    self.validate_field(heap, field, &value, &mut validated, state)?
                } else {
                    Ok(value)
                }
            } else {
                let location = if self.config.loc_by_alias {
                    primary
                } else {
                    &field.name
                };
                let error = line(
                    "missing",
                    "Field required",
                    vec![Json::from(location)],
                    json::project(heap, input, json::Projection::Validation).unwrap_or(Json::Null),
                    None,
                );
                errors.push(if input_dict.is_some() {
                    error
                } else {
                    error.with_original(heap, input.clone(), Value::None)?
                });
                continue;
            };
            match value {
                Ok(value) => validated.insert(heap, &field.name, value)?,
                Err(mut items) => {
                    for item in &mut items {
                        item.line.loc.insert(0, Json::from(location));
                    }
                    errors.extend(items);
                }
            }
        }
        state.score.merge(Score {
            exactness: Exactness::Exact,
            fields: Some(provided.len()),
        });
        if let Some(input_dict) = input_dict.filter(|_| self.config.extra != ExtraBehavior::Ignore)
        {
            for (key, value) in heap.dict_items(input_dict)? {
                let Some(name) = heap.native_unicode(&key)? else {
                    errors.push(line(
                        "invalid_key",
                        "Keys should be strings",
                        vec![Json::from(string_value(heap, &key)?)],
                        json::project(heap, &key, json::Projection::Validation)
                            .unwrap_or(Json::Null),
                        None,
                    ));
                    continue;
                };
                if matched.contains(name.as_ref()) {
                    continue;
                }
                if let Some(extra) = &extra {
                    let object = extra.get()?.object().expect("model extra dictionary");
                    heap.dict_set(object, key.clone(), value)?;
                    provided.push(key);
                } else {
                    errors.push(line(
                        "extra_forbidden",
                        "Extra inputs are not permitted",
                        vec![Json::from(name.as_ref())],
                        json::project(heap, &value, json::Projection::Validation)
                            .unwrap_or(Json::Null),
                        None,
                    ));
                }
            }
        }
        if !errors.is_empty() {
            return Ok(Err(errors));
        }

        let dictionary = validated.dictionary(heap)?;
        let object = if let Some(instance) = self_instance {
            if !heap.is_subclass(heap.type_of(instance)?, self.class)? {
                return Err(RuntimeError::TypeError(
                    "self_instance must belong to the validated model class".into(),
                ));
            }
            instance.object().ok_or_else(|| {
                RuntimeError::TypeError("self_instance must be a model instance".into())
            })?
        } else {
            heap.instance(self.class)?
        };
        let value = Value::Object(object);
        let _instance = heap.root(value.clone())?;
        let fields_set = heap.set_from_values(provided)?;
        let fields_set = heap.root(Value::Object(fields_set))?;
        heap.replace_instance_dictionary(object, dictionary)?;
        heap.object_setattr(
            value.clone(),
            "__pydantic_extra__",
            extra
                .as_ref()
                .map(RootGuard::get)
                .transpose()?
                .unwrap_or(Value::None),
        )?;
        heap.object_setattr(value.clone(), "__pydantic_private__", Value::None)?;
        heap.object_setattr(value.clone(), "__pydantic_fields_set__", fields_set.get()?)?;
        Ok(Ok(value))
    }

    fn validate_field(
        &self,
        heap: &mut Heap,
        field: &ModelField,
        input: &Value,
        fields: &mut ValidatedFields<'_>,
        state: &mut ValidationState<'_>,
    ) -> NativeValidation {
        let data = if field.plan.observes_validation_data() {
            Value::Object(fields.dictionary(heap)?)
        } else {
            Value::None
        };
        let outer = state.scope.clone();
        state.scope.config = self.callback_config.clone();
        state.scope.data = data;
        state.scope.field_name = Value::from(field.name.clone());
        let result = field.plan.validate(heap, input, state);
        state.scope = outer;
        result
    }

    pub(super) fn serialize(
        &self,
        heap: &mut Heap,
        value: &Value,
        state: &mut SerializationState<'_>,
    ) -> RuntimeResult<Value> {
        let json = state.json;
        let class = heap.type_of(value)?;
        if !heap.is_subclass(class, self.class)? {
            return Err(RuntimeError::Unsupported(
                "native model serialization requires an instance",
            ));
        }
        if class != self.class
            && state
                .session
                .options
                .polymorphic_serialization
                .unwrap_or(self.polymorphic_serialization)
            && let Some(output) = state.session.serialize_subtype(heap, value)?
        {
            return Ok(output);
        }
        let result = heap.dict()?;
        let _result = heap.root(Value::Object(result))?;
        self.serialize_declared_fields(heap, value, state, |heap, name, value| {
            heap.dict_set(result, Value::from(name), value)
        })?;
        if self.config.extra == ExtraBehavior::Allow {
            let extra = heap.get_attribute(value.clone(), "__pydantic_extra__")?;
            if let Some(object) = extra.get()?.object() {
                for (key, value) in heap.dict_items(object)? {
                    if state.exclude_none && value == Value::None {
                        continue;
                    }
                    let value = serialize_any(heap, &value, json)?;
                    heap.dict_set(result, key, value)?;
                }
            }
        }
        Ok(Value::Object(result))
    }

    pub(super) fn direct_json(
        &self,
        heap: &mut Heap,
        value: &Value,
        state: &mut SerializationState<'_>,
    ) -> RuntimeResult<Option<Json>> {
        let alias = state.by_alias.unwrap_or(self.config.serialize_by_alias);
        if self.config.extra == ExtraBehavior::Allow
            || (alias && !self.distinct_output_aliases)
            || heap.type_of(value)? != self.class
        {
            return Ok(None);
        }
        // Preserve the original timing of callbacks and projection errors. Later
        // field serializers can run Python code before earlier values are encoded.
        let mut fields = Vec::with_capacity(self.fields.len());
        self.serialize_declared_fields(heap, value, state, |heap, name, value| {
            let root = heap.root_object(&value)?;
            fields.push((name, value, root));
            Ok(())
        })?;
        let mut output = Map::new();
        for (name, value, _pin) in fields {
            output.insert(name.to_owned(), json::project_serialized_field(heap, &value)?);
        }
        Ok(Some(Json::Object(output)))
    }

    fn serialize_declared_fields<'a>(
        &'a self,
        heap: &mut Heap,
        value: &Value,
        state: &mut SerializationState<'_>,
        mut output: impl FnMut(&Heap, &'a str, Value) -> RuntimeResult<()>,
    ) -> RuntimeResult<()> {
        let json = state.json;
        let alias = state.by_alias.unwrap_or(self.config.serialize_by_alias);
        for field in &self.fields {
            if field.serialization_exclude {
                continue;
            }
            let field_value = heap.get_attribute(value.clone(), &field.name)?;
            let field_value = field_value.get()?;
            if state.exclude_none && field_value == Value::None {
                continue;
            }
            let serialized = match &field.serialization {
                Some(serializer) => serializer.apply_at(
                    heap,
                    &field_value,
                    state.session.options,
                    Some((value, &field.name)),
                )?,
                None => None,
            };
            let field_value = match serialized {
                Some(value) => serialize_any(heap, &value, json)?,
                None => field.plan.serialize(heap, &field_value, state)?,
            };
            let name = field
                .serialization_alias
                .as_deref()
                .filter(|_| alias)
                .unwrap_or(&field.name);
            output(heap, name, field_value)?;
        }
        Ok(())
    }
}

fn read_field(
    heap: &mut Heap,
    input: &Value,
    dictionary: Option<ObjectHandle>,
    name: &str,
) -> RuntimeResult<Option<Value>> {
    if let Some(dictionary) = dictionary {
        return heap.dict_get(dictionary, &Value::from(name));
    }
    match heap.get_attribute(input.clone(), name) {
        Ok(value) => value.get().map(Some),
        Err(error) if heap.import_attribute_missing(&error)? => Ok(None),
        Err(error) => Err(error),
    }
}

impl ModelField {
    fn compile(
        context: &mut GraphCompiler<'_>,
        name: String,
        raw: Value,
        config: ModelConfig,
        depth: usize,
    ) -> RuntimeResult<Self> {
        let heap = context.heap;
        let record = fields(heap, &raw)?;
        allowed(
            &record,
            &[
                "type",
                "schema",
                "validation_alias",
                "serialization_alias",
                "serialization_exclude",
                "metadata",
            ],
        )?;
        if text(heap, required(&record, "type")?, "type")? != "model-field" {
            return Err(RuntimeError::TypeError(
                "expected model-field schema".into(),
            ));
        }
        let validation_alias = lookup(&record, "validation_alias")
            .map(|value| text(heap, value, "validation_alias"))
            .transpose()?;
        let serialization_alias = lookup(&record, "serialization_alias")
            .map(|value| text(heap, value, "serialization_alias"))
            .transpose()?;
        let serialization_exclude = lookup(&record, "serialization_exclude")
            .map(|value| boolean(value, "serialization_exclude"))
            .transpose()?
            .unwrap_or(false);
        let schema = required(&record, "schema")?;
        let definition = fields(heap, schema)?;
        let (raw, default, validate_default) =
            if text(heap, required(&definition, "type")?, "type")? == "default" {
                allowed(
                    &definition,
                    &[
                        "type",
                        "schema",
                        "default",
                        "default_factory",
                        "default_factory_takes_data",
                        "validate_default",
                        "metadata",
                    ],
                )?;
                if lookup(&definition, "default_factory_takes_data")
                    .is_some_and(|value| *value != Value::Bool(false))
                {
                    return Err(RuntimeError::Unsupported(
                        "native model default factory with validated data",
                    ));
                }
                let default = match (
                    lookup(&definition, "default"),
                    lookup(&definition, "default_factory"),
                ) {
                    (Some(value), None) => match managed_enum_default(heap, value)? {
                        Some(member) => DefaultValue::ManagedEnum(member),
                        None => DefaultValue::Static(json::project(
                            heap,
                            value,
                            json::Projection::Validation,
                        )?),
                    },
                    (None, Some(factory)) => DefaultValue::Factory(factory.clone()),
                    _ => {
                        return Err(RuntimeError::ValueError(
                            "default schema requires a default value or factory".into(),
                        ));
                    }
                };
                let validate_default = lookup(&definition, "validate_default")
                    .map(|value| boolean(value, "validate_default"))
                    .transpose()?
                    .unwrap_or(config.validate_default);
                (
                    required(&definition, "schema")?,
                    Some(default),
                    validate_default,
                )
            } else {
                (schema, None, false)
            };
        let raw = raw.object().ok_or_else(|| {
            RuntimeError::TypeError("model field schema must be a dictionary".into())
        })?;
        let spec = heap.dict_get(raw, &Value::from("serialization"))?;
        let serialization = match (context.serializer_module, spec.as_ref()) {
            (Some(module), Some(spec)) => Some(SerializationOverride::compile_at(
                heap,
                module,
                spec.clone(),
                true,
            )?),
            _ => None,
        };
        let plan_source = if spec.is_some() {
            let copy = heap.dict()?;
            let copy = heap.root(Value::Object(copy))?;
            let target = copy.get()?.object().expect("copied field schema");
            for (key, value) in heap.dict_items(raw)? {
                if key != Value::from("serialization") {
                    heap.dict_set(target, key, value)?;
                }
            }
            copy
        } else {
            heap.root(Value::Object(raw))?
        };
        let plan = FieldPlan::compile(context, &plan_source.get()?, config.strict, None, depth)?;
        Ok(Self {
            name,
            validation_alias,
            serialization_alias,
            serialization_exclude,
            plan,
            serialization,
            default,
            validate_default,
        })
    }
}

impl FieldPlan {
    fn observes_validation_data(&self) -> bool {
        match self {
            // A nested model sets up its own scope before validating its fields.
            Self::Any | Self::Leaf { .. } | Self::Decimal(_) | Self::Url(_) | Self::Model(_) => false,
            Self::Nullable(inner) | Self::After { inner, .. } | Self::List { items: inner, .. } => {
                inner.observes_validation_data()
            }
            Self::Dictionary { keys, values, .. } => {
                keys.observes_validation_data() || values.observes_validation_data()
            }
            Self::Union { choices, .. } => choices.iter().any(|(plan, _)| plan.observes_validation_data()),
            // The callback, its wrap handler, or graph reached through these nodes
            // may retain the scope even after returning to this field.
            Self::Callback(_) | Self::Collection(_) | Self::Reference(_) => true,
        }
    }

    pub(super) fn compile(
        context: &mut GraphCompiler<'_>,
        raw: &Value,
        strict: Option<bool>,
        config: Option<&Value>,
        depth: usize,
    ) -> RuntimeResult<Self> {
        let heap = context.heap;
        if depth > 64 {
            return Err(RuntimeError::Unsupported(
                "pydantic model field nesting exceeds 64",
            ));
        }
        let record = fields(heap, raw)?;
        let kind = text(heap, required(&record, "type")?, "type")?;
        match kind.as_str() {
            "any" => {
                allowed(&record, &["type", "metadata", "ref"])?;
                Ok(Self::Any)
            }
            "model" => Ok(Self::Model(Box::new(ModelPlan::compile(
                context,
                raw,
                config,
                depth + 1,
            )?))),
            "decimal" => DecimalPlan::compile(heap, &record, strict).map(Self::Decimal),
            "url" => UrlPlan::compile(heap, context.module, &record, strict).map(Self::Url),
            "function-wrap" | "function-plain" => CallbackPlan::compile(
                context, &record, strict, depth, kind == "function-wrap",
            ).map(|plan| Self::Callback(Box::new(plan))),
            "set" | "enum" => CollectionPlan::compile(context, raw, strict, config, depth)
                .map(|plan| Self::Collection(Box::new(plan))),
            "typed-dict" if managed_typed_dict(&record) => {
                CollectionPlan::compile(context, raw, strict, config, depth)
                    .map(|plan| Self::Collection(Box::new(plan)))
            }
            "definition-ref" => {
                allowed(&record, &["type", "schema_ref", "metadata", "ref"])?;
                let name = text(heap, required(&record, "schema_ref")?, "schema_ref")?;
                Ok(Self::Reference(context.reference(name)))
            }
            "definitions" => {
                allowed(
                    &record,
                    &["type", "schema", "definitions", "metadata", "ref"],
                )?;
                context.compile_definitions(
                    required(&record, "definitions")?,
                    strict,
                    depth + 1,
                )?;
                Self::compile(
                    context,
                    required(&record, "schema")?,
                    strict,
                    config,
                    depth + 1,
                )
            }
            "nullable" => {
                allowed(&record, &["type", "metadata", "schema", "ref"])?;
                Ok(Self::Nullable(Box::new(Self::compile(
                    context,
                    required(&record, "schema")?,
                    strict,
                    None,
                    depth + 1,
                )?)))
            }
            "list" => {
                allowed(
                    &record,
                    &[
                        "type",
                        "metadata",
                        "strict",
                        "items_schema",
                        "ref",
                        "min_length",
                        "max_length",
                    ],
                )?;
                let items = match lookup(&record, "items_schema") {
                    Some(value) => Self::compile(context, value, strict, None, depth + 1)?,
                    None => Self::Any,
                };
                let strict = lookup(&record, "strict")
                    .map(|value| boolean(value, "strict"))
                    .transpose()?
                    .or(strict);
                Ok(Self::List {
                    items: Box::new(items),
                    strict,
                    min_length: list_length_option(heap, &record, "min_length")?,
                    max_length: list_length_option(heap, &record, "max_length")?,
                    omit: module_export(heap, context.module, "PydanticOmit")?,
                })
            }
            "dict" => {
                allowed(
                    &record,
                    &[
                        "type",
                        "metadata",
                        "strict",
                        "keys_schema",
                        "values_schema",
                        "ref",
                    ],
                )?;
                let strict_container = lookup(&record, "strict")
                    .map(|value| boolean(value, "strict"))
                    .transpose()?
                    .or(strict);
                let key_plan = match lookup(&record, "keys_schema") {
                    Some(value) => Self::compile(context, value, strict, None, depth + 1)?,
                    None => Self::Any,
                };
                let value_plan = match lookup(&record, "values_schema") {
                    Some(value) => Self::compile(context, value, strict, None, depth + 1)?,
                    None => Self::Any,
                };
                Ok(Self::Dictionary {
                    keys: Box::new(key_plan),
                    values: Box::new(value_plan),
                    strict: strict_container,
                })
            }
            "union" => compile_union(context, &record, strict, depth),
            "function-after" => {
                allowed(&record, &["type", "metadata", "function", "schema", "ref"])?;
                let function = fields(heap, required(&record, "function")?)?;
                allowed(&function, &["type", "function"])?;
                if text(heap, required(&function, "type")?, "type")? != "no-info" {
                    return Err(RuntimeError::Unsupported(
                        "native model validator with info argument",
                    ));
                }
                let function = required(&function, "function")?.clone();
                let label = callable_name(heap, &function)?;
                let inner = Self::compile(
                    context,
                    required(&record, "schema")?,
                    strict,
                    None,
                    depth + 1,
                )?;
                Ok(Self::After {
                    inner: Box::new(inner),
                    function,
                    label,
                })
            }
            _ => {
                let mut raw = Map::new();
                for (name, value) in record {
                    if !matches!(name.as_str(), "metadata" | "ref") {
                        let value = json::project_schema_option(heap, &name, &value)?;
                        raw.insert(name, value);
                    }
                }
                if matches!(kind.as_str(), "int" | "str" | "bool" | "float" | "typed-dict") {
                    if let Some(strict) = strict {
                        raw.entry("strict").or_insert(Json::Bool(strict));
                    }
                }
                let raw = Json::Object(raw);
                let title = super::schema::schema_title(&raw);
                NativeSchema::compile_for_python(&raw)
                    .map(|plan| Self::Leaf { plan, title })
                    .map_err(|error| RuntimeError::ValueError(error.to_string()))
            }
        }
    }

    pub(super) fn edges(&self, output: &mut Vec<Value>) {
        match self {
            Self::Any | Self::Leaf { .. } | Self::Reference(_) => {}
            Self::Decimal(plan) => plan.edges(output),
            Self::Url(plan) => plan.edges(output),
            Self::Callback(plan) => plan.edges(output),
            Self::Collection(plan) => plan.edges(output),
            Self::Model(model) => model.edges(output),
            Self::Nullable(inner) => inner.edges(output),
            Self::List { items, omit, .. } => {
                output.push(Value::Object(*omit));
                items.edges(output);
            }
            Self::Dictionary { keys, values, .. } => {
                keys.edges(output);
                values.edges(output);
            }
            Self::Union { choices, .. } => {
                for (choice, _) in choices {
                    choice.edges(output);
                }
            }
            Self::After { inner, function, .. } => {
                output.push(function.clone());
                inner.edges(output);
            }
        }
    }

    fn validate(
        &self,
        heap: &mut Heap,
        input: &Value,
        state: &mut ValidationState<'_>,
    ) -> NativeValidation {
        self.validate_with_instance(heap, input, state, None)
    }

    pub(super) fn validate_with_instance(
        &self,
        heap: &mut Heap,
        input: &Value,
        state: &mut ValidationState<'_>,
        self_instance: Option<&Value>,
    ) -> NativeValidation {
        let options = state.options;
        if self_instance.is_some()
            && !matches!(self, Self::Model(_) | Self::Reference(_) | Self::After { .. })
        {
            return Err(RuntimeError::Unsupported(
                "self_instance requires a native model schema",
            ));
        }
        match self {
            Self::Any => {
                // In a smart union, Any outranks lax coercions but does not
                // preempt a preceding strict match or a later exact match.
                state.score.exactness = state.score.exactness.min(Exactness::Strict);
                Ok(Ok(input.clone()))
            }
            Self::Model(model) => model.validate(heap, input, state, self_instance),
            Self::Reference(id) => state.validate_reference(heap, *id, input, self_instance),
            Self::Url(plan) => plan.validate(heap, input, state),
            Self::Callback(plan) => plan.validate(heap, input, state),
            Self::Collection(plan) => plan.validate(heap, input, state),
            Self::Decimal(plan) => {
                let result = plan.validate(heap, input, options)?;
                if let Ok(value) = &result {
                    let quality = if options.json {
                        Exactness::Strict
                    } else if *value == *input {
                        Exactness::Exact
                    } else {
                        Exactness::Lax
                    };
                    state.score.exactness = state.score.exactness.min(quality);
                }
                Ok(result)
            }
            Self::Nullable(_) if *input == Value::None => Ok(Ok(Value::None)),
            Self::Nullable(inner) => inner.validate(heap, input, state),
            Self::Leaf { plan, title } => {
                let scalar = matches!(
                    title.as_str(),
                    "int" | "constrained-int" | "str" | "constrained-str" | "bool" | "none"
                );
                let mut original = false;
                let raw = if scalar && input.object().is_some() {
                    if let Some(text) = heap.native_unicode(input)? {
                        Json::from(text.as_ref())
                    } else if let Some(integer) = heap.native_integer(input)? {
                        pyrustc_web_compat_core::bigint_json(&integer)
                    } else {
                        // A scalar type error needs the actual Python value,
                        // not a traversal of a possibly recursive container.
                        original = true;
                        Json::Object(Map::new())
                    }
                } else {
                    json::project(heap, input, json::Projection::Validation)?
                };
                Ok(match plan.validate_with_strict(&raw, options.strict) {
                    Ok(value) if raw == value => Ok(input.clone()),
                    Ok(value) => {
                        if plan.validate_with_strict(&raw, Some(true)).is_err() {
                            state.score.exactness = state.score.exactness.min(Exactness::Lax);
                        } else if title == "float" && matches!(input, Value::Int(_)) {
                            // An integer is accepted by a strict float schema,
                            // but converting it to float is not an exact match.
                            state.score.exactness = state.score.exactness.min(Exactness::Strict);
                        }
                        Ok(json::materialize(heap, &value)?)
                    }
                    Err(errors) => {
                        let errors = errors
                            .into_iter()
                            .map(|error| {
                                if !original {
                                    return Ok(NativeLineError::from(error));
                                }
                                let context = match &error.ctx {
                                    Some(context) => json::materialize(heap, context)?,
                                    None => Value::None,
                                };
                                NativeLineError::from(error).with_original(
                                    heap,
                                    input.clone(),
                                    context,
                                )
                            })
                            .collect::<RuntimeResult<_>>()?;
                        Err(errors)
                    }
                })
            }
            Self::List {
                items,
                strict,
                min_length,
                max_length,
                omit,
            } => {
                let strict = options.strict.or(*strict).unwrap_or(false);
                let incoming = match input
                    .object()
                    .map(|object| heap.kind(object).map(|kind| (object, kind)))
                    .transpose()?
                {
                    Some((object, ObjectKind::List)) => heap.list_items(object)?,
                    Some((object, ObjectKind::Tuple)) if !strict => {
                        state.score.exactness = state.score.exactness.min(Exactness::Lax);
                        heap.tuple_items(object)?
                    }
                    _ => {
                        let message = if options.json {
                            "Input should be a valid array"
                        } else {
                            "Input should be a valid list"
                        };
                        return Ok(Err(vec![line(
                            "list_type",
                            message,
                            Vec::new(),
                            Json::Null,
                            None,
                        )
                        .with_original(heap, input.clone(), Value::None)?]));
                    }
                };
                let result = heap.list(Vec::with_capacity(incoming.len()))?;
                let _result = heap.root(Value::Object(result))?;
                let mut errors = Vec::new();
                let mut processed = 0;
                // pydantic-core elides a bare Any item validator. Copy these
                // items without lowering the list's own union match quality.
                let validate_items = !matches!(items.as_ref(), Self::Any);
                for (index, value) in incoming.iter().enumerate() {
                    let validated = if validate_items {
                        match items.validate(heap, value, state) {
                            Err(RuntimeError::Raised(exception))
                                if heap.exception_matches(exception, *omit)? =>
                            {
                                heap.clear_exception(exception)?;
                                continue;
                            }
                            other => other?,
                        }
                    } else {
                        Ok(value.clone())
                    };
                    // Check after validating the item. Line errors count toward
                    // the upper bound, while an omitted item does not.
                    processed += 1;
                    if let Some(maximum) = max_length.filter(|maximum| processed > *maximum) {
                        return Ok(Err(vec![list_length_error(
                            heap,
                            input,
                            false,
                            maximum,
                            incoming.len(),
                        )?]));
                    }
                    match validated {
                        Ok(value) => heap.list_append(result, value)?,
                        Err(mut items) => {
                            for item in &mut items {
                                item.line.loc.insert(0, Json::from(index));
                            }
                            errors.extend(items);
                        }
                    }
                }
                if !errors.is_empty() {
                    return Ok(Err(errors));
                }
                if let Some(minimum) = min_length.filter(|minimum| processed < *minimum) {
                    return Ok(Err(vec![list_length_error(
                        heap, input, true, minimum, processed,
                    )?]));
                }
                Ok(Ok(Value::Object(result)))
            }
            Self::Dictionary {
                keys,
                values,
                strict,
            } => validate_dictionary(heap, input, state, keys, values, *strict),
            Self::Union { choices, smart } => validate_union(heap, input, state, choices, *smart),
            Self::After { inner, function, .. } => {
                let value = match inner.validate_with_instance(heap, input, state, self_instance)? {
                    Ok(value) => value,
                    Err(errors) => return Ok(Err(errors)),
                };
                let _value = heap.root(value.clone())?;
                let mut args = CallArgs::default();
                args.positional(value);
                match heap.call_value(function.clone(), args) {
                    Ok(value) => value.get().map(Ok),
                    Err(error) => validator_error(heap, input, error),
                }
            }
        }
    }

    pub(super) fn serialize(
        &self,
        heap: &mut Heap,
        value: &Value,
        state: &mut SerializationState<'_>,
    ) -> RuntimeResult<Value> {
        let json = state.json;
        match self {
            Self::Any => serialize_any(heap, value, json),
            Self::Model(model) => model.serialize(heap, value, state),
            Self::Decimal(plan) => plan.serialize(heap, value, json),
            Self::Url(plan) => plan.serialize(heap, value, json),
            Self::Callback(plan) => plan.serialize(heap, value, state),
            Self::Collection(plan) => plan.serialize(heap, value, state),
            Self::Nullable(_) if *value == Value::None => Ok(Value::None),
            Self::Nullable(inner) => inner.serialize(heap, value, state),
            Self::After { inner, .. } => inner.serialize(heap, value, state),
            Self::Reference(id) => state.serialize_reference(heap, *id, value),
            Self::Leaf { plan, .. } => {
                let raw = json::project(heap, value, json::Projection::Serialization)?;
                let result = plan
                    .serialize_value_with_exclude_none(&raw, state.exclude_none)
                    .map_err(RuntimeError::ValueError)?;
                if json || raw != result {
                    json::materialize(heap, &result)
                } else {
                    Ok(value.clone())
                }
            }
            Self::List { items, .. } => {
                let source = value.object().ok_or_else(|| {
                    RuntimeError::TypeError("expected list from validated model".into())
                })?;
                let incoming = heap.list_items(source)?;
                let result = heap.list(Vec::with_capacity(incoming.len()))?;
                let _result = heap.root(Value::Object(result))?;
                for value in incoming {
                    let value = items.serialize(heap, &value, state)?;
                    heap.list_append(result, value)?;
                }
                Ok(Value::Object(result))
            }
            Self::Dictionary { keys, values, .. } => {
                serialize_dictionary(heap, value, state, keys, values)
            }
            Self::Union { choices, .. } => {
                for (choice, _) in choices {
                    if choice.matches_output(heap, value, state.definitions(), 0)? {
                        return choice.serialize(heap, value, state);
                    }
                }
                serialize_any(heap, value, json)
            }
        }
    }

    pub(super) fn title(&self, definitions: &[FieldPlan], depth: usize) -> RuntimeResult<String> {
        self.title_inner(definitions, depth, &mut HashSet::new())
    }

    fn title_inner(
        &self,
        definitions: &[FieldPlan],
        depth: usize,
        active: &mut HashSet<usize>,
    ) -> RuntimeResult<String> {
        if depth > 64 {
            return Ok("...".into());
        }
        Ok(match self {
            Self::Any => "any".into(),
            Self::Leaf { title, .. } => title.clone(),
            Self::Decimal(_) => "decimal".into(),
            Self::Url(_) => "url".into(),
            Self::Callback(plan) => plan.title(),
            Self::Collection(plan) => plan.title(definitions, depth + 1)?,
            Self::Model(plan) => plan.title().into(),
            Self::Nullable(inner) => format!(
                "nullable[{}]",
                inner.title_inner(definitions, depth + 1, active)?
            ),
            Self::List { items, .. } => format!(
                "list[{}]",
                items.title_inner(definitions, depth + 1, active)?
            ),
            Self::Dictionary { keys, values, .. } => format!(
                "dict[{},{}]",
                keys.title_inner(definitions, depth + 1, active)?,
                values.title_inner(definitions, depth + 1, active)?
            ),
            Self::Union { choices, .. } => {
                let titles = choices
                    .iter()
                    .map(|(choice, _)| choice.title_inner(definitions, depth + 1, active))
                    .collect::<RuntimeResult<Vec<_>>>()?;
                format!("union[{}]", titles.join(","))
            }
            Self::Reference(id) => {
                if !active.insert(*id) {
                    return Ok("...".into());
                }
                let title = definitions[*id].title_inner(definitions, depth + 1, active);
                active.remove(id);
                title?
            }
            Self::After { inner, label, .. } => format!(
                "function-after[{label}(), {}]",
                inner.title_inner(definitions, depth + 1, active)?
            ),
        })
    }

    pub(super) fn matches_output(
        &self,
        heap: &Heap,
        value: &Value,
        definitions: &[FieldPlan],
        depth: usize,
    ) -> RuntimeResult<bool> {
        if depth > 64 {
            return Ok(false);
        }
        let kind = value.object().map(|value| heap.kind(value)).transpose()?;
        match self {
            Self::Any => Ok(true),
            Self::Model(model) => heap.is_subclass(heap.type_of(value)?, model.class),
            Self::Decimal(plan) => plan.matches_instance(heap, value),
            Self::Url(plan) => plan.matches(heap, value),
            Self::Callback(_) => Ok(false),
            Self::Collection(plan) => plan.matches_output(heap, value),
            Self::Nullable(inner) => Ok(*value == Value::None
                || inner.matches_output(heap, value, definitions, depth + 1)?),
            Self::List { .. } => Ok(kind == Some(ObjectKind::List)),
            Self::Dictionary { .. } => Ok(kind == Some(ObjectKind::Dict)),
            Self::Reference(id) => {
                definitions[*id].matches_output(heap, value, definitions, depth + 1)
            }
            Self::After { inner, .. } => inner.matches_output(heap, value, definitions, depth + 1),
            Self::Leaf { plan, .. } => {
                match json::project(heap, value, json::Projection::Validation) {
                    Ok(projected) => Ok(plan.validate_with_strict(&projected, Some(true)).is_ok()),
                    Err(RuntimeError::Unsupported(_)) => Ok(false),
                    Err(error) => Err(error),
                }
            }
            Self::Union { choices, .. } => {
                for (choice, _) in choices {
                    if choice.matches_output(heap, value, definitions, depth + 1)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
        }
    }
}

fn compile_union(
    context: &mut GraphCompiler<'_>,
    record: &[(String, Value)],
    strict: Option<bool>,
    depth: usize,
) -> RuntimeResult<FieldPlan> {
    let heap = context.heap;
    allowed(
        record,
        &[
            "type",
            "choices",
            "mode",
            "auto_collapse",
            "metadata",
            "ref",
        ],
    )?;
    let mode = lookup(record, "mode")
        .map(|mode| text(heap, mode, "mode"))
        .transpose()?;
    let smart = match mode.as_deref() {
        None | Some("smart") => true,
        Some("left_to_right") => false,
        _ => return Err(RuntimeError::ValueError("invalid union schema mode".into())),
    };
    let auto_collapse = lookup(record, "auto_collapse")
        .map(|value| boolean(value, "auto_collapse"))
        .transpose()?
        .unwrap_or(true);
    let choices = required(record, "choices")?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("union choices must be a list".into()))?;
    let mut plans = Vec::new();
    for choice in heap.list_items(choices)? {
        let (schema, name) = match choice
            .object()
            .map(|object| heap.kind(object).map(|kind| (object, kind)))
            .transpose()?
        {
            Some((object, ObjectKind::Tuple | ObjectKind::List)) => {
                let pair = if heap.kind(object)? == ObjectKind::Tuple {
                    heap.tuple_items(object)?
                } else {
                    heap.list_items(object)?
                };
                let [schema, name] = pair.as_slice() else {
                    return Err(RuntimeError::TypeError(
                        "union choice label needs a schema and string".into(),
                    ));
                };
                (
                    schema.clone(),
                    Some(text(heap, name, "union choice label")?),
                )
            }
            _ => (choice, None),
        };
        plans.push((
            FieldPlan::compile(context, &schema, strict, None, depth + 1)?,
            name,
        ));
    }
    if plans.is_empty() {
        return Err(RuntimeError::ValueError(
            "union schema needs at least one choice".into(),
        ));
    }
    if auto_collapse && plans.len() == 1 {
        return Ok(plans.pop().expect("one choice").0);
    }
    Ok(FieldPlan::Union {
        choices: plans,
        smart,
    })
}

fn validate_union(
    heap: &mut Heap,
    input: &Value,
    state: &mut ValidationState<'_>,
    choices: &[(FieldPlan, Option<String>)],
    smart: bool,
) -> NativeValidation {
    let old_score = state.score;
    let mut best: Option<(RootGuard, Score)> = None;
    let mut errors = Vec::new();
    for (choice, label) in choices {
        state.score = Score::default();
        let attempt = choice.validate(heap, input, state);
        let score = state.score;
        state.score = old_score;
        match attempt? {
            Ok(value)
                if !smart || (score.exactness == Exactness::Exact && score.fields.is_none()) =>
            {
                state.score.merge(score);
                return Ok(Ok(value));
            }
            Ok(value) if best.as_ref().is_none_or(|(_, old)| score.better_than(*old)) => {
                best = Some((heap.root(value)?, score));
            }
            Ok(_) => {}
            Err(mut failures) if best.is_none() => {
                let location = Json::String(match label {
                    Some(label) => label.clone(),
                    None => state.title(choice)?,
                });
                for failure in &mut failures {
                    failure.line.loc.insert(0, location.clone());
                }
                errors.extend(failures);
            }
            Err(_) => {}
        }
    }
    if let Some((value, score)) = best {
        state.score.merge(score);
        Ok(Ok(value.get()?))
    } else {
        Ok(Err(errors))
    }
}

fn validate_dictionary(
    heap: &mut Heap,
    input: &Value,
    state: &mut ValidationState<'_>,
    keys: &FieldPlan,
    values: &FieldPlan,
    strict: Option<bool>,
) -> NativeValidation {
    let mut dictionary = input
        .object()
        .filter(|handle| heap.kind(*handle) == Ok(ObjectKind::Dict));
    let mut mapping = None;
    if dictionary.is_none()
        && input.object().is_some()
        && !state.options.json
        && !state.options.strict.or(strict).unwrap_or(false)
    {
        match heap.get_attribute(input.clone(), "keys") {
            Ok(_) => {
                let target = heap.dict()?;
                mapping = Some(heap.root(Value::Object(target))?);
                heap.dictionary_update_into(target, input.clone())?;
                dictionary = Some(target);
                state.score.exactness = state.score.exactness.min(Exactness::Lax);
            }
            Err(error) if heap.import_attribute_missing(&error)? => {}
            Err(error) => return Err(error),
        }
    }
    let _mapping = mapping;
    let Some(dictionary) = dictionary else {
        let message = if state.options.json {
            "Input should be an object"
        } else {
            "Input should be a valid dictionary"
        };
        return Ok(Err(vec![line(
            "dict_type",
            message,
            Vec::new(),
            json::project(heap, input, json::Projection::Validation).unwrap_or(Json::Null),
            None,
        )]));
    };
    let output = heap.dict()?;
    let _output = heap.root(Value::Object(output))?;
    let mut errors = Vec::new();
    for (key, value) in heap.dict_items(dictionary)? {
        let validated_key = keys.validate(heap, &key, state)?;
        let rooted_key = match &validated_key {
            Ok(key) => Some(heap.root(key.clone())?),
            Err(_) => None,
        };
        let validated_value = values.validate(heap, &value, state)?;
        match (validated_key, validated_value) {
            (Ok(_), Ok(value)) => {
                heap.dict_set(output, rooted_key.expect("validated key").get()?, value)?
            }
            (key_result, value_result) => {
                let location = match key {
                    Value::Int(key) => pyrustc_web_compat_core::bigint_json(&key),
                    value => Json::String(string_value(heap, &value)?),
                };
                if let Err(mut failures) = key_result {
                    for failure in &mut failures {
                        failure
                            .line
                            .loc
                            .splice(0..0, [location.clone(), Json::from("[key]")]);
                    }
                    errors.extend(failures);
                }
                if let Err(mut failures) = value_result {
                    for failure in &mut failures {
                        failure.line.loc.insert(0, location.clone());
                    }
                    errors.extend(failures);
                }
            }
        }
    }
    if errors.is_empty() {
        Ok(Ok(Value::Object(output)))
    } else {
        Ok(Err(errors))
    }
}

fn serialize_dictionary(
    heap: &mut Heap,
    value: &Value,
    state: &mut SerializationState<'_>,
    keys: &FieldPlan,
    values: &FieldPlan,
) -> RuntimeResult<Value> {
    let source = value.object().ok_or_else(|| {
        RuntimeError::TypeError("native dict serializer expects a dictionary".into())
    })?;
    let output = heap.dict()?;
    let _output = heap.root(Value::Object(output))?;
    for (key, value) in heap.dict_items(source)? {
        let key = keys.serialize(heap, &key, state)?;
        let key = if state.json {
            match key {
                Value::Bool(true) => Value::from("true"),
                Value::Bool(false) => Value::from("false"),
                value @ (Value::Unicode(_) | Value::Int(_) | Value::Float(_) | Value::None) => {
                    string_result(heap, &value)?
                }
                _ => return Err(RuntimeError::Unsupported("native dict JSON key type")),
            }
        } else {
            key
        };
        let key = heap.root(key)?;
        let value = values.serialize(heap, &value, state)?;
        heap.dict_set(output, key.get()?, value)?;
    }
    Ok(Value::Object(output))
}

pub(super) fn serialize_any(heap: &Heap, value: &Value, json: bool) -> RuntimeResult<Value> {
    if !json {
        return Ok(value.clone());
    }
    json::materialize(
        heap,
        &json::project(heap, value, json::Projection::Serialization)?,
    )
}

pub(super) fn validator_error(heap: &Heap, input: &Value, error: RuntimeError) -> NativeValidation {
    let (object, kind, label, raised) = match error {
        RuntimeError::ValueError(ref message) => (
            heap.builtin_exception(
                BuiltinType::ValueError,
                vec![Value::from(message.clone())],
                None,
            )?,
            "value_error",
            "Value error",
            false,
        ),
        RuntimeError::Raised(object) => {
            if heap.exception_matches(object, heap.builtin_type(BuiltinType::AssertionError)?)? {
                (object, "assertion_error", "Assertion failed", true)
            } else if heap.exception_matches(object, heap.builtin_type(BuiltinType::ValueError)?)? {
                (object, "value_error", "Value error", true)
            } else {
                return Err(error);
            }
        }
        error => return Err(error),
    };
    let exception = heap.root(Value::Object(object))?;
    if raised {
        heap.clear_exception(object)?;
    }
    let message = string_value(heap, &exception.get()?)?;
    let context = heap.dict()?;
    let context = heap.root(Value::Object(context))?;
    heap.dict_set(
        context.get()?.object().expect("validator error context"),
        Value::from("error"),
        exception.get()?,
    )?;
    let line = line(
        kind,
        &format!("{label}, {message}"),
        Vec::new(),
        Json::Null,
        None,
    )
    .with_original(heap, input.clone(), context.get()?)?;
    Ok(Err(vec![line]))
}

fn line(kind: &str, msg: &str, loc: Vec<Json>, input: Json, ctx: Option<Json>) -> NativeLineError {
    LineError {
        kind: kind.into(),
        loc,
        msg: msg.into(),
        input,
        ctx,
    }
    .into()
}

fn list_length_error(
    heap: &Heap,
    input: &Value,
    minimum: bool,
    expected: usize,
    actual: usize,
) -> RuntimeResult<NativeLineError> {
    let (kind, limit, comparison) = if minimum {
        ("too_short", "min_length", "at least")
    } else {
        ("too_long", "max_length", "at most")
    };
    let plural = if expected == 1 { "" } else { "s" };
    let context = heap.root(Value::Object(heap.dict()?))?;
    let dictionary = context.get()?.object().expect("error context dictionary");
    for (key, value) in [
        ("field_type", Value::from("List")),
        (limit, Value::Int(expected.into())),
        ("actual_length", Value::Int(actual.into())),
    ] {
        heap.dict_set(dictionary, Value::from(key), value)?;
    }
    line(
        kind,
        &format!(
            "List should have {comparison} {expected} item{plural} after validation, not {actual}"
        ),
        Vec::new(),
        Json::Null,
        None,
    )
    .with_original(heap, input.clone(), context.get()?)
}
