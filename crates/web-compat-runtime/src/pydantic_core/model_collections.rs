//! Managed collection plans retain Python classes, members and child callbacks.
//! This finite surface covers the stock FastAPI set/Enum/TypedDict schemas;
//! options without native semantics fail during compilation, before validation.
use super::model::{FieldPlan, allowed, fields, lookup, required, serialize_any, text};
use super::model_graph::{Exactness, GraphCompiler, Score, SerializationState, ValidationState};
use super::schema::{NativeLineError, NativeValidation};
use super::*;
use pyrustc_web_compat_core::LineError;
use serde_json::Value as Json;

pub(super) enum CollectionPlan {
    Set(SetPlan),
    Enum(EnumPlan),
    TypedDict(TypedDictPlan),
}

pub(super) fn managed_typed_dict(record: &[(String, Value)]) -> bool {
    ["cls", "computed_fields", "extras_schema", "config"]
        .iter()
        .any(|option| lookup(record, option).is_some())
        || matches!(lookup(record, "extra_behavior"), Some(Value::Unicode(mode)) if mode.as_ref() == "allow")
}

pub(super) struct SetPlan {
    items: Box<FieldPlan>,
    strict: Option<bool>,
}

struct EnumMember {
    member: Value,
    value: Value,
    hash: i64,
}

pub(super) struct EnumPlan {
    class: ObjectHandle,
    name: String,
    members: Vec<EnumMember>,
    expected: String,
    strict: Option<bool>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Extra {
    Ignore,
    Allow,
    Forbid,
}

struct TypedField {
    name: String,
    required: bool,
    plan: FieldPlan,
}

pub(super) struct TypedDictPlan {
    class: Option<ObjectHandle>,
    name: String,
    fields: Vec<TypedField>,
    strict: Option<bool>,
    extra: Extra,
    config: Value,
}

impl CollectionPlan {
    pub(super) fn compile(
        context: &mut GraphCompiler<'_>,
        raw: &Value,
        inherited_strict: Option<bool>,
        config: Option<&Value>,
        depth: usize,
    ) -> RuntimeResult<Self> {
        if depth > 64 {
            return Err(RuntimeError::Unsupported(
                "pydantic collection schema nesting exceeds 64",
            ));
        }
        let record = fields(context.heap, raw)?;
        match text(context.heap, required(&record, "type")?, "type")?.as_str() {
            "set" => {
                allowed(
                    &record,
                    &["type", "items_schema", "strict", "metadata", "ref"],
                )?;
                let inherited_strict = config_strict(context.heap, config)?.or(inherited_strict);
                let items = match lookup(&record, "items_schema") {
                    Some(schema) => {
                        FieldPlan::compile(context, schema, inherited_strict, config, depth + 1)?
                    }
                    None => FieldPlan::Any,
                };
                Ok(Self::Set(SetPlan {
                    items: Box::new(items),
                    strict: flag(&record, "strict")?.or(inherited_strict),
                }))
            }
            "enum" => EnumPlan::compile(
                context.heap,
                &record,
                config_strict(context.heap, config)?.or(inherited_strict),
            )
            .map(Self::Enum),
            "typed-dict" => {
                TypedDictPlan::compile(context, &record, inherited_strict, config, depth)
                    .map(Self::TypedDict)
            }
            _ => Err(RuntimeError::ValueError(
                "expected a managed collection schema".into(),
            )),
        }
    }

    pub(super) fn edges(&self, output: &mut Vec<Value>) {
        match self {
            Self::Set(plan) => plan.items.edges(output),
            Self::Enum(plan) => {
                output.push(Value::Object(plan.class));
                for item in &plan.members {
                    output.extend([item.member.clone(), item.value.clone()]);
                }
            }
            Self::TypedDict(plan) => {
                output.extend(plan.class.map(Value::Object));
                output.push(plan.config.clone());
                for field in &plan.fields {
                    field.plan.edges(output);
                }
            }
        }
    }

    pub(super) fn validate(
        &self,
        heap: &mut Heap,
        input: &Value,
        state: &mut ValidationState<'_>,
    ) -> NativeValidation {
        let _input = heap.root(input.clone())?;
        match self {
            Self::Set(plan) => plan.validate(heap, input, state),
            Self::Enum(plan) => plan.validate(heap, input, state),
            Self::TypedDict(plan) => plan.validate(heap, input, state),
        }
    }

    pub(super) fn serialize(
        &self,
        heap: &mut Heap,
        value: &Value,
        state: &mut SerializationState<'_>,
    ) -> RuntimeResult<Value> {
        let _value = heap.root(value.clone())?;
        match self {
            Self::Set(plan) => plan.serialize(heap, value, state),
            Self::Enum(plan) => {
                if !state.json {
                    return Ok(value.clone());
                }
                if !heap.is_subclass(heap.type_of(value)?, plan.class)? {
                    return Err(RuntimeError::Unsupported(
                        "native enum serializer requires its Enum instance",
                    ));
                }
                let value = heap.get_attribute(value.clone(), "value")?;
                serialize_any(heap, &value.get()?, true)
            }
            Self::TypedDict(plan) => plan.serialize(heap, value, state),
        }
    }

    pub(super) fn title(&self, definitions: &[FieldPlan], depth: usize) -> RuntimeResult<String> {
        Ok(match self {
            Self::Set(plan) => format!("set[{}]", plan.items.title(definitions, depth + 1)?),
            Self::Enum(plan) => format!("enum[{}]", plan.name),
            Self::TypedDict(plan) => plan.name.clone(),
        })
    }

    pub(super) fn matches_output(&self, heap: &Heap, value: &Value) -> RuntimeResult<bool> {
        match self {
            Self::Set(_) => Ok(value.object().map(|object| heap.kind(object)).transpose()?
                == Some(ObjectKind::Set)),
            Self::Enum(plan) => heap.is_subclass(heap.type_of(value)?, plan.class),
            Self::TypedDict(_) => Ok(value.object().map(|object| heap.kind(object)).transpose()?
                == Some(ObjectKind::Dict)),
        }
    }
}

impl SetPlan {
    fn validate(
        &self,
        heap: &mut Heap,
        input: &Value,
        state: &mut ValidationState<'_>,
    ) -> NativeValidation {
        let kind = input.object().map(|object| heap.kind(object)).transpose()?;
        let exact = kind == Some(ObjectKind::Set);
        let strict = state.options.strict.or(self.strict).unwrap_or(false);
        if (!exact && strict && !state.options.json)
            || heap.native_unicode(input)?.is_some()
            || matches!(input, Value::Bytes(_))
            || matches!(kind, Some(ObjectKind::Dict | ObjectKind::ByteArray))
            || (state.options.json && kind != Some(ObjectKind::List))
        {
            return failure(
                heap,
                "set_type",
                "Input should be a valid set",
                input,
                Vec::new(),
                None,
            );
        }
        let iterator = match get_iterator(heap, input.clone()) {
            Ok(iterator) => iterator,
            Err(error) if heap.error_matches(&error, BuiltinType::TypeError)? => {
                discard_exception(heap, &error)?;
                return failure(
                    heap,
                    "set_type",
                    "Input should be a valid set",
                    input,
                    Vec::new(),
                    None,
                );
            }
            Err(error) => return Err(error),
        };
        if !exact {
            state.score.exactness = state.score.exactness.min(if state.options.json {
                Exactness::Strict
            } else {
                Exactness::Lax
            });
        }
        let output = heap.set_from_values(Vec::new())?;
        let _output = heap.root(Value::Object(output))?;
        let mut errors = Vec::new();
        let mut index = 0usize;
        loop {
            let value = match iterator_next(heap, &iterator.get()?) {
                Ok(Some(value)) => value,
                Ok(None) => break,
                Err(RuntimeError::Raised(object)) => {
                    let exception = heap.root(Value::Object(object))?;
                    heap.clear_exception(object)?;
                    let class = heap.type_metadata(heap.type_of(&exception.get()?)?)?.name;
                    let error = format!("{class}: {}", string_value(heap, &exception.get()?)?);
                    errors.push(error_line(
                        heap,
                        "iteration_error",
                        &format!("Error iterating over object, error: {error}"),
                        input.clone(),
                        vec![Json::from(index)],
                        Some(serde_json::json!({"error":error})),
                    )?);
                    break;
                }
                Err(error) => return Err(error),
            };
            let raw = value.get()?;
            match self.items.validate_with_instance(heap, &raw, state, None)? {
                Ok(value) => {
                    let _value = heap.root(value.clone())?;
                    match heap.set_add(output, value.clone()) {
                        Ok(()) => {}
                        Err(error) if heap.error_matches(&error, BuiltinType::TypeError)? => {
                            discard_exception(heap, &error)?;
                            errors.push(error_line(
                                heap,
                                "set_item_not_hashable",
                                "Set items should be hashable",
                                value,
                                vec![Json::from(index)],
                                None,
                            )?);
                        }
                        Err(error) => return Err(error),
                    }
                }
                Err(mut failures) => {
                    for error in &mut failures {
                        error.line.loc.insert(0, Json::from(index));
                    }
                    errors.extend(failures);
                }
            }
            index += 1;
        }
        if errors.is_empty() {
            Ok(Ok(Value::Object(output)))
        } else {
            Ok(Err(errors))
        }
    }

    fn serialize(
        &self,
        heap: &mut Heap,
        value: &Value,
        state: &mut SerializationState<'_>,
    ) -> RuntimeResult<Value> {
        let Some(source) = value
            .object()
            .filter(|object| heap.kind(*object) == Ok(ObjectKind::Set))
        else {
            return Err(RuntimeError::Unsupported(
                "native set serializer requires a set",
            ));
        };
        let output = if state.json {
            heap.list(Vec::new())?
        } else {
            heap.set_from_values(Vec::new())?
        };
        let _output = heap.root(Value::Object(output))?;
        for item in heap.set_items(source)? {
            let value = self.items.serialize(heap, &item, state)?;
            if state.json {
                heap.list_append(output, value)?;
            } else {
                heap.set_add(output, value)?;
            }
        }
        Ok(Value::Object(output))
    }
}

impl EnumPlan {
    fn compile(
        heap: &Heap,
        record: &[(String, Value)],
        strict: Option<bool>,
    ) -> RuntimeResult<Self> {
        // These are plain stock Enum schemas, not int/float/str-subtype enum schemas.
        allowed(
            record,
            &["type", "cls", "members", "strict", "metadata", "ref"],
        )?;
        let class = required(record, "cls")?
            .object()
            .filter(|class| heap.kind(*class) == Ok(ObjectKind::Type))
            .ok_or_else(|| RuntimeError::TypeError("enum schema cls must be a type".into()))?;
        let _class = heap.root(Value::Object(class))?;
        let source = required(record, "members")?
            .object()
            .ok_or_else(|| RuntimeError::TypeError("enum schema members must be a list".into()))?;
        let raw = heap.list_items(source)?;
        if raw.is_empty() {
            return Err(RuntimeError::ValueError(
                "enum schema needs at least one member".into(),
            ));
        }
        let _roots = raw
            .iter()
            .map(|value| heap.root(value.clone()))
            .collect::<RuntimeResult<Vec<_>>>()?;
        let mut caller = heap.clone();
        let mut members = Vec::new();
        let mut labels = Vec::new();
        let mut values = Vec::new();
        for member in raw {
            if !heap.is_subclass(heap.type_of(&member)?, class)? {
                return Err(RuntimeError::TypeError(
                    "enum schema member is not an instance of cls".into(),
                ));
            }
            let value = caller.get_attribute(member.clone(), "value")?.get()?;
            let root = heap.root(value.clone())?;
            if heap.native_unicode(&value)?.is_none() {
                return Err(RuntimeError::Unsupported(
                    "managed enum schema currently requires string member values",
                ));
            }
            labels.push(representation_value(heap, &value)?);
            let hash = crate::native_hash::native_hash_value(&mut caller, value.clone())?;
            members.push(EnumMember {
                member,
                value,
                hash,
            });
            values.push(root);
        }
        Ok(Self {
            class,
            name: heap.type_qualname(class)?,
            members,
            expected: expected_list(&labels),
            strict: flag(record, "strict")?.or(strict),
        })
    }

    fn validate(
        &self,
        heap: &mut Heap,
        input: &Value,
        state: &mut ValidationState<'_>,
    ) -> NativeValidation {
        if heap.type_of(input)? == self.class {
            return Ok(Ok(input.clone()));
        }
        if state.options.strict.or(self.strict).unwrap_or(false) && !state.options.json {
            return failure(
                heap,
                "is_instance_of",
                &format!("Input should be an instance of {}", self.name),
                input,
                Vec::new(),
                Some(serde_json::json!({"class":self.name})),
            );
        }
        // CP's plain Enum validator first performs a hashed literal lookup,
        // then invokes the actual class on a miss (including unhashable input).
        match crate::native_hash::native_hash_value(heap, input.clone()) {
            Ok(hash) => {
                for member in self.members.iter().filter(|member| member.hash == hash) {
                    match compare_values(
                        heap,
                        member.value.clone(),
                        input.clone(),
                        Comparison::Equal,
                    )
                    .and_then(|same| truthy(heap, &same))
                    {
                        Ok(true) => {
                            state.score.exactness = state.score.exactness.min(Exactness::Lax);
                            return Ok(Ok(member.member.clone()));
                        }
                        Ok(false) => {}
                        Err(error @ RuntimeError::Unsupported(_)) => return Err(error),
                        Err(error) => {
                            // Like PyDict lookup errors, failed equality here
                            // falls back to the real Enum class call.
                            discard_exception(heap, &error)?;
                            break;
                        }
                    }
                }
            }
            Err(error @ RuntimeError::Unsupported(_)) => return Err(error),
            Err(error) => discard_exception(heap, &error)?,
        }
        let mut arguments = CallArgs::default();
        arguments.positional(input.clone());
        match heap.call_value(Value::Object(self.class), arguments) {
            Ok(value) => {
                state.score.exactness = state.score.exactness.min(Exactness::Lax);
                Ok(Ok(value.get()?))
            }
            Err(error) if heap.error_matches(&error, BuiltinType::ValueError)? => {
                discard_exception(heap, &error)?;
                failure(
                    heap,
                    "enum",
                    &format!("Input should be {}", self.expected),
                    input,
                    Vec::new(),
                    Some(serde_json::json!({"expected":self.expected})),
                )
            }
            Err(error) => Err(error),
        }
    }
}

impl TypedDictPlan {
    fn compile(
        context: &mut GraphCompiler<'_>,
        record: &[(String, Value)],
        inherited_strict: Option<bool>,
        outer: Option<&Value>,
        depth: usize,
    ) -> RuntimeResult<Self> {
        let heap = context.heap;
        allowed(
            record,
            &[
                "type",
                "fields",
                "cls",
                "computed_fields",
                "extra_behavior",
                "extras_schema",
                "config",
                "total",
                "strict",
                "metadata",
                "ref",
            ],
        )?;
        if let Some(computed) = lookup(record, "computed_fields") {
            let object = computed
                .object()
                .ok_or_else(|| RuntimeError::TypeError("computed_fields must be a list".into()))?;
            if !heap.list_items(object)?.is_empty() {
                return Err(RuntimeError::Unsupported(
                    "managed TypedDict computed fields are not implemented",
                ));
            }
        }
        if lookup(record, "extras_schema").is_some_and(|value| *value != Value::None) {
            return Err(RuntimeError::Unsupported(
                "managed TypedDict extras schemas are not implemented",
            ));
        }
        let class = lookup(record, "cls")
            .filter(|value| **value != Value::None)
            .map(|value| {
                value
                    .object()
                    .filter(|object| heap.kind(*object) == Ok(ObjectKind::Type))
                    .ok_or_else(|| {
                        RuntimeError::TypeError("TypedDict schema cls must be a type".into())
                    })
            })
            .transpose()?;
        let name = class
            .map(|class| heap.type_metadata(class).map(|metadata| metadata.name))
            .transpose()?
            .unwrap_or_else(|| "typed-dict".into());
        let mut strict = inherited_strict;
        let mut extra = Extra::Ignore;
        for source in [outer, lookup(record, "config")]
            .into_iter()
            .flatten()
            .filter(|value| **value != Value::None)
        {
            for (key, value) in fields(heap, source)? {
                match key.as_str() {
                    // The node's diagnostic name comes from cls, not the
                    // config title (the outer validator handles its title).
                    "title" => {
                        text(heap, &value, "title")?;
                    }
                    "strict" => strict = Some(boolean(&value, "strict")?),
                    "extra_fields_behavior" => extra = extra_behavior(heap, &value)?,
                    _ => {
                        return Err(RuntimeError::ValueError(format!(
                            "unsupported managed TypedDict config option {key:?}"
                        )));
                    }
                }
            }
        }
        if let Some(value) = lookup(record, "extra_behavior") {
            extra = extra_behavior(heap, value)?;
        }
        let total = flag(record, "total")?.unwrap_or(true);
        let mut plans = Vec::new();
        for (name, field) in fields(heap, required(record, "fields")?)? {
            let field = fields(heap, &field)?;
            allowed(&field, &["type", "schema", "required", "metadata"])?;
            if text(heap, required(&field, "type")?, "type")? != "typed-dict-field" {
                return Err(RuntimeError::ValueError("expected typed-dict-field".into()));
            }
            plans.push(TypedField {
                name,
                required: flag(&field, "required")?.unwrap_or(total),
                plan: FieldPlan::compile(
                    context,
                    required(&field, "schema")?,
                    strict,
                    None,
                    depth + 1,
                )?,
            });
        }
        Ok(Self {
            class,
            name,
            fields: plans,
            strict: flag(record, "strict")?.or(strict),
            extra,
            config: lookup(record, "config")
                .or(outer)
                .cloned()
                .unwrap_or(Value::None),
        })
    }

    fn validate(
        &self,
        heap: &mut Heap,
        input: &Value,
        state: &mut ValidationState<'_>,
    ) -> NativeValidation {
        let mut source = input
            .object()
            .filter(|object| heap.kind(*object) == Ok(ObjectKind::Dict));
        let mut mapping = None;
        if source.is_none()
            && !state.options.json
            && !state.options.strict.or(self.strict).unwrap_or(false)
            && is_mapping(heap, input)?
        {
            let object = heap.dict()?;
            mapping = Some(heap.root(Value::Object(object))?);
            heap.dictionary_update_into(object, input.clone())?;
            source = Some(object);
            state.score.exactness = state.score.exactness.min(Exactness::Lax);
        }
        let _mapping = mapping;
        let Some(source) = source else {
            return failure(
                heap,
                "dict_type",
                if state.options.json {
                    "Input should be an object"
                } else {
                    "Input should be a valid dictionary"
                },
                input,
                Vec::new(),
                None,
            );
        };
        let output = heap.dict()?;
        let _output = heap.root(Value::Object(output))?;
        let mut provided = 0;
        let mut errors = Vec::new();
        for field in &self.fields {
            let Some(value) = heap.dict_get(source, &Value::from(field.name.clone()))? else {
                if field.required {
                    errors.push(error_line(
                        heap,
                        "missing",
                        "Field required",
                        input.clone(),
                        vec![Json::from(field.name.clone())],
                        None,
                    )?);
                }
                continue;
            };
            let _value = heap.root(value.clone())?;
            let old_scope = state.scope.clone();
            state.scope.config = self.config.clone();
            state.scope.data = Value::Object(output);
            state.scope.field_name = Value::from(field.name.clone());
            let result = field.plan.validate_with_instance(heap, &value, state, None);
            state.scope = old_scope;
            match result? {
                Ok(value) => {
                    provided += 1;
                    heap.dict_set(output, Value::from(field.name.clone()), value)?;
                }
                Err(mut failures) => {
                    for error in &mut failures {
                        error.line.loc.insert(0, Json::from(field.name.clone()));
                    }
                    errors.extend(failures);
                }
            }
        }
        if self.extra != Extra::Ignore {
            for (key, value) in heap.dict_items(source)? {
                let Some(name) = heap.native_unicode(&key)? else {
                    errors.push(error_line(
                        heap,
                        "invalid_key",
                        "Keys should be strings",
                        key.clone(),
                        vec![location(heap, &key)?],
                        None,
                    )?);
                    continue;
                };
                if self.fields.iter().any(|field| field.name == name.as_ref()) {
                    continue;
                }
                if self.extra == Extra::Allow {
                    heap.dict_set(output, key, value)?;
                } else {
                    errors.push(error_line(
                        heap,
                        "extra_forbidden",
                        "Extra inputs are not permitted",
                        value,
                        vec![Json::from(name.as_ref())],
                        None,
                    )?);
                }
            }
        }
        state.score.merge(Score {
            exactness: Exactness::Exact,
            fields: Some(provided),
        });
        if errors.is_empty() {
            Ok(Ok(Value::Object(output)))
        } else {
            Ok(Err(errors))
        }
    }

    fn serialize(
        &self,
        heap: &mut Heap,
        value: &Value,
        state: &mut SerializationState<'_>,
    ) -> RuntimeResult<Value> {
        let Some(source) = value
            .object()
            .filter(|object| heap.kind(*object) == Ok(ObjectKind::Dict))
        else {
            return Err(RuntimeError::Unsupported(
                "native TypedDict serializer requires a dictionary",
            ));
        };
        let output = heap.dict()?;
        let _output = heap.root(Value::Object(output))?;
        // Serialization follows input order, preserving only declared fields
        // unless the actual schema enables arbitrary extras.
        for (key, value) in heap.dict_items(source)? {
            if state.exclude_none && value == Value::None {
                continue;
            }
            let Some(name) = heap.native_unicode(&key)? else {
                if self.extra == Extra::Allow {
                    return Err(RuntimeError::Unsupported(
                        "managed TypedDict serialization of non-string extra keys",
                    ));
                }
                continue;
            };
            let serialized =
                if let Some(field) = self.fields.iter().find(|field| field.name == name.as_ref()) {
                    Some(field.plan.serialize(heap, &value, state)?)
                } else if self.extra == Extra::Allow {
                    Some(serialize_any(heap, &value, state.json)?)
                } else {
                    None
                };
            if let Some(value) = serialized {
                heap.dict_set(output, key, value)?;
            }
        }
        Ok(Value::Object(output))
    }
}

/// Retain actual Enum defaults. Ordinary JSON defaults still take the existing
/// fresh-materialization path, so mutable defaults do not start aliasing.
pub(super) fn managed_enum_default(heap: &Heap, value: &Value) -> RuntimeResult<Option<Value>> {
    if value.object().is_none() {
        return Ok(None);
    }
    let modules = heap.modules_dict()?;
    let Some(module) = heap
        .dict_get(modules, &Value::from("enum"))?
        .and_then(|value| value.object())
    else {
        return Ok(None);
    };
    if heap.kind(module)? != ObjectKind::Module {
        return Ok(None);
    }
    let Some(class) = heap
        .get_attr(module, "Enum")?
        .and_then(|value| value.object())
    else {
        return Ok(None);
    };
    if heap.kind(class)? != ObjectKind::Type {
        return Ok(None);
    }
    Ok(heap
        .is_subclass(heap.type_of(value)?, class)?
        .then(|| value.clone()))
}

fn is_mapping(heap: &mut Heap, value: &Value) -> RuntimeResult<bool> {
    // A keys() lookalike is insufficient: pydantic-core requires Mapping.
    let modules = heap.modules_dict()?;
    let Some(module) = heap
        .dict_get(modules, &Value::from("_collections_abc"))?
        .and_then(|value| value.object())
    else {
        return Ok(false);
    };
    if heap.kind(module)? != ObjectKind::Module {
        return Ok(false);
    }
    let Some(class) = heap
        .get_attr(module, "Mapping")?
        .and_then(|value| value.object())
    else {
        return Ok(false);
    };
    let value = heap.abc_instancecheck(class, value.clone())?;
    truthy(heap, &value)
}

fn flag(record: &[(String, Value)], key: &str) -> RuntimeResult<Option<bool>> {
    lookup(record, key)
        .map(|value| boolean(value, key))
        .transpose()
}

fn config_strict(heap: &Heap, config: Option<&Value>) -> RuntimeResult<Option<bool>> {
    match config.filter(|value| **value != Value::None) {
        Some(config) => flag(&fields(heap, config)?, "strict"),
        None => Ok(None),
    }
}

fn boolean(value: &Value, key: &str) -> RuntimeResult<bool> {
    if let Value::Bool(value) = value {
        Ok(*value)
    } else {
        Err(RuntimeError::TypeError(format!(
            "CoreSchema {key:?} must be a boolean"
        )))
    }
}

fn extra_behavior(heap: &Heap, value: &Value) -> RuntimeResult<Extra> {
    match text(heap, value, "extra_behavior")?.as_str() {
        "allow" => Ok(Extra::Allow),
        "ignore" => Ok(Extra::Ignore),
        "forbid" => Ok(Extra::Forbid),
        _ => Err(RuntimeError::ValueError(
            "invalid TypedDict extra_behavior".into(),
        )),
    }
}

fn expected_list(items: &[String]) -> String {
    match items {
        [item] => item.clone(),
        [first, second] => format!("{first} or {second}"),
        _ => format!(
            "{} or {}",
            items[..items.len() - 1].join(", "),
            items.last().expect("enum members")
        ),
    }
}

fn location(heap: &Heap, value: &Value) -> RuntimeResult<Json> {
    if let Some(integer) = heap.native_integer(value)? {
        return Ok(pyrustc_web_compat_core::bigint_json(&integer));
    }
    Ok(Json::from(string_value(heap, value)?))
}

fn discard_exception(heap: &Heap, error: &RuntimeError) -> RuntimeResult<()> {
    if let RuntimeError::Raised(object) = error {
        heap.clear_exception(*object)?;
    }
    Ok(())
}

fn error_line(
    heap: &Heap,
    kind: &str,
    message: &str,
    input: Value,
    loc: Vec<Json>,
    ctx: Option<Json>,
) -> RuntimeResult<NativeLineError> {
    let context = ctx
        .as_ref()
        .map(|value| json::materialize(heap, value))
        .transpose()?
        .unwrap_or(Value::None);
    NativeLineError::from(LineError {
        kind: kind.into(),
        msg: message.into(),
        loc,
        input: Json::Null,
        ctx,
    })
    .with_original(heap, input, context)
}

fn failure(
    heap: &Heap,
    kind: &str,
    message: &str,
    input: &Value,
    loc: Vec<Json>,
    ctx: Option<Json>,
) -> NativeValidation {
    Ok(Err(vec![error_line(
        heap,
        kind,
        message,
        input.clone(),
        loc,
        ctx,
    )?]))
}
