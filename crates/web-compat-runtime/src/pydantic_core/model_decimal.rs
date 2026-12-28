//! Decimal CoreSchema validation invokes the compiled stdlib class through the
//! native object ABI and retains its exact instances and context objects.
use super::model::ModelOptions;
use super::schema::{NativeLineError, NativeValidation};
use super::*;
use pyrustc_web_compat_core::LineError;
use serde_json::Value as Json;

struct Bound {
    name: &'static str,
    operation: Comparison,
    error: &'static str,
    message: &'static str,
    value: Value,
}

pub(super) struct DecimalPlan {
    decimal: ObjectHandle,
    decimal_exception: ObjectHandle,
    strict: bool,
    allow_infinite: bool,
    bounds: Vec<Bound>,
}

impl DecimalPlan {
    pub(super) fn matches_instance(&self, heap: &Heap, value: &Value) -> RuntimeResult<bool> {
        heap.is_subclass(heap.type_of(value)?, self.decimal)
    }

    pub(super) fn compile(
        heap: &Heap,
        fields: &[(String, Value)],
        inherited_strict: Option<bool>,
    ) -> RuntimeResult<Self> {
        for (name, _) in fields {
            if !matches!(
                name.as_str(),
                "type" | "metadata" | "strict" | "allow_inf_nan" | "le" | "lt" | "ge" | "gt"
            ) {
                return Err(RuntimeError::ValueError(format!(
                    "unsupported Decimal schema option {name:?}"
                )));
            }
        }
        let get = |name: &str| {
            fields
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value)
        };
        let flag = |name, default| match get(name) {
            None => Ok(default),
            Some(Value::Bool(value)) => Ok(*value),
            _ => Err(RuntimeError::TypeError(format!(
                "Decimal schema {name:?} must be a boolean"
            ))),
        };
        let strict = flag("strict", inherited_strict.unwrap_or(false))?;
        let allow_infinite = flag("allow_inf_nan", false)?;
        let mut caller = heap.clone();
        let module = caller.import_module("decimal")?;
        let module = module
            .get()?
            .object()
            .ok_or_else(|| RuntimeError::TypeError("decimal must be a module".into()))?;
        let decimal = module_export(heap, module, "Decimal")?;
        let decimal_exception = module_export(heap, module, "DecimalException")?;
        let mut plan = Self {
            decimal,
            decimal_exception,
            strict,
            allow_infinite,
            bounds: Vec::new(),
        };
        let limits = [
            (
                "le",
                Comparison::LessEqual,
                "less_than_equal",
                "less than or equal to",
            ),
            ("lt", Comparison::Less, "less_than", "less than"),
            (
                "ge",
                Comparison::GreaterEqual,
                "greater_than_equal",
                "greater than or equal to",
            ),
            ("gt", Comparison::Greater, "greater_than", "greater than"),
        ];
        let mut roots = Vec::new();
        for (name, operation, error, message) in limits {
            let Some(input) = get(name) else { continue };
            let options = ModelOptions {
                strict: Some(false),
                ..ModelOptions::default()
            };
            let value = match plan.convert(&mut caller, input, options)? {
                Ok(value) => value,
                Err(_) => {
                    return Err(RuntimeError::ValueError(format!(
                        "{name:?} must be coercible to a Decimal instance"
                    )));
                }
            };
            roots.push(heap.root(value.clone())?);
            plan.bounds.push(Bound {
                name,
                operation,
                error,
                message,
                value,
            });
        }
        Ok(plan)
    }

    pub(super) fn edges(&self, output: &mut Vec<Value>) {
        output.extend([
            Value::Object(self.decimal),
            Value::Object(self.decimal_exception),
        ]);
        output.extend(self.bounds.iter().map(|bound| bound.value.clone()));
    }

    fn convert(&self, heap: &mut Heap, input: &Value, options: ModelOptions) -> NativeValidation {
        let strict = options.strict.unwrap_or(self.strict);
        let class = heap.type_of(input)?;
        if class == self.decimal {
            return Ok(Ok(input.clone()));
        }
        let _input = heap.root(input.clone())?;
        let is_decimal = heap.is_subclass(class, self.decimal)?;
        let kind = input.object().map(|handle| heap.kind(handle)).transpose()?;
        let parse_sequence = match kind {
            Some(ObjectKind::Tuple) if class == heap.builtin_type(BuiltinType::Tuple)? => {
                heap.tuple_len(input.object().expect("tuple"))? == 3
            }
            Some(ObjectKind::List) if options.json => {
                heap.list_len(input.object().expect("list"))? == 3
            }
            _ => false,
        } && !strict;
        let argument = if is_decimal || parse_sequence {
            input.clone()
        } else if !strict || options.json {
            match input {
                Value::Float(value) if options.json => Value::from(value.to_string()),
                Value::Float(_) => string_result(heap, input)?,
                Value::Unicode(_) | Value::Int(_) => input.clone(),
                Value::Object(_)
                    if matches!(
                        kind,
                        Some(ObjectKind::UnicodeSubclass | ObjectKind::IntSubclass)
                    ) =>
                {
                    input.clone()
                }
                _ => return decimal_type_error(heap, input),
            }
        } else {
            let context = dictionary(heap, "class", Value::from("Decimal"))?;
            let error = error("is_instance_of", "Input should be an instance of Decimal")
                .with_original(heap, input.clone(), context.get()?)?;
            return Ok(Err(vec![error]));
        };

        let mut args = CallArgs::default();
        args.positional(argument);
        match heap.call_value(Value::Object(self.decimal), args) {
            Ok(value) => value.get().map(Ok),
            Err(RuntimeError::Raised(error)) => {
                let parse_error = heap.exception_matches(error, self.decimal_exception)?;
                let type_error =
                    heap.exception_matches(error, heap.builtin_type(BuiltinType::TypeError)?)?;
                if parse_error || type_error || parse_sequence {
                    heap.clear_exception(error)?;
                    if parse_sequence || type_error {
                        return decimal_type_error(heap, input);
                    }
                    let error = self::error("decimal_parsing", "Input should be a valid decimal")
                        .with_original(heap, input.clone(), Value::None)?;
                    return Ok(Err(vec![error]));
                }
                Err(RuntimeError::Raised(error))
            }
            Err(error) => Err(error),
        }
    }

    pub(super) fn validate(
        &self,
        heap: &mut Heap,
        input: &Value,
        options: ModelOptions,
    ) -> NativeValidation {
        let value = match self.convert(heap, input, options)? {
            Ok(value) => heap.root(value)?,
            Err(errors) => return Ok(Err(errors)),
        };
        if !self.allow_infinite && !call_boolean(heap, &value.get()?, "is_finite")? {
            let error = error("finite_number", "Input should be a finite number").with_original(
                heap,
                input.clone(),
                Value::None,
            )?;
            return Ok(Err(vec![error]));
        }
        let nan = !self.bounds.is_empty() && call_boolean(heap, &value.get()?, "is_nan")?;
        for bound in &self.bounds {
            if nan
                || !truthy(
                    heap,
                    &compare_values(heap, value.get()?, bound.value.clone(), bound.operation)?,
                )?
            {
                let message = format!(
                    "Input should be {} {}",
                    bound.message,
                    string_value(heap, &bound.value)?
                );
                let context = dictionary(heap, bound.name, bound.value.clone())?;
                let error = error(bound.error, &message).with_original(
                    heap,
                    input.clone(),
                    context.get()?,
                )?;
                return Ok(Err(vec![error]));
            }
        }
        value.get().map(Ok)
    }

    pub(super) fn serialize(&self, heap: &Heap, value: &Value, json: bool) -> RuntimeResult<Value> {
        if !heap.is_subclass(heap.type_of(value)?, self.decimal)? {
            return Err(RuntimeError::Unsupported(
                "native Decimal serializer requires a Decimal instance",
            ));
        }
        if json {
            string_result(heap, value)
        } else {
            Ok(value.clone())
        }
    }
}

fn call_boolean(heap: &mut Heap, instance: &Value, name: &str) -> RuntimeResult<bool> {
    let method = heap.get_attribute(instance.clone(), name)?;
    let value = heap.call_value(method.get()?, CallArgs::default())?;
    truthy(heap, &value.get()?)
}

fn dictionary(heap: &Heap, key: &str, value: Value) -> RuntimeResult<RootGuard> {
    let context = heap.dict()?;
    let root = heap.root(Value::Object(context))?;
    heap.dict_set(context, Value::from(key), value)?;
    Ok(root)
}

fn decimal_type_error(heap: &Heap, input: &Value) -> NativeValidation {
    let error = error(
        "decimal_type",
        "Decimal input should be an integer, float, string or Decimal object",
    )
    .with_original(heap, input.clone(), Value::None)?;
    Ok(Err(vec![error]))
}

fn error(kind: &str, message: &str) -> NativeLineError {
    LineError {
        kind: kind.into(),
        loc: Vec::new(),
        msg: message.into(),
        input: Json::Null,
        ctx: None,
    }
    .into()
}

pub(super) fn decimal_string(heap: &Heap, value: &Value) -> RuntimeResult<Option<String>> {
    let cache = heap.modules_dict()?;
    let Some(module) = heap
        .dict_get(cache, &Value::from("decimal"))?
        .and_then(|value| value.object())
    else {
        return Ok(None);
    };
    if heap.kind(module)? != ObjectKind::Module {
        return Ok(None);
    }
    let Some(class) = heap
        .get_attr(module, "Decimal")?
        .and_then(|value| value.object())
    else {
        return Ok(None);
    };
    if heap.kind(class)? == ObjectKind::Type && heap.is_subclass(heap.type_of(value)?, class)? {
        return string_value(heap, value).map(Some);
    }
    Ok(None)
}
