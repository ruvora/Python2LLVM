use super::super::model::{allowed, lookup};
use super::super::model_graph::{Exactness, ValidationState};
use super::super::schema::{NativeLineError, NativeValidation};
use super::*;
use pyrustc_web_compat_core::LineError;
use serde_json::Value as Json;

pub(in crate::pydantic_core) struct UrlPlan {
    class: ObjectHandle,
    strict: bool,
    preserve: bool,
}

impl UrlPlan {
    pub(in crate::pydantic_core) fn compile(
        heap: &Heap,
        module: ObjectHandle,
        record: &[(String, Value)],
        strict: Option<bool>,
    ) -> RuntimeResult<Self> {
        allowed(
            record,
            &["type", "metadata", "ref", "strict", "preserve_empty_path"],
        )?;
        let option = |name: &str, default: bool| -> RuntimeResult<bool> {
            match lookup(record, name) {
                None => Ok(default),
                Some(Value::Bool(value)) => Ok(*value),
                Some(_) => Err(RuntimeError::TypeError(format!(
                    "url {name} must be a boolean"
                ))),
            }
        };
        Ok(Self {
            class: module_export(heap, module, "Url")?,
            strict: option("strict", strict.unwrap_or(false))?,
            preserve: option("preserve_empty_path", false)?,
        })
    }

    pub(in crate::pydantic_core) fn edges(&self, output: &mut Vec<Value>) {
        output.push(Value::Object(self.class));
    }

    pub(in crate::pydantic_core) fn matches(
        &self,
        heap: &Heap,
        value: &Value,
    ) -> RuntimeResult<bool> {
        Ok(from_value(heap, value)?.is_some_and(|data| !data.multi))
    }

    pub(in crate::pydantic_core) fn validate(
        &self,
        heap: &Heap,
        input: &Value,
        state: &mut ValidationState<'_>,
    ) -> NativeValidation {
        if let Some(url) = from_value(heap, input)? {
            if !url.multi {
                return Ok(Ok(input.clone()));
            }
        }
        let strict = state.options.strict.unwrap_or(self.strict);
        let text = if let Some(text) = heap.native_unicode(input)? {
            text
        } else if !strict && let Some(bytes) = heap.native_bytes(input)? {
            match std::str::from_utf8(&bytes) {
                Ok(text) => Rc::from(text),
                Err(_) => {
                    return failure(
                        heap,
                        input,
                        "url_type",
                        "URL input should be a string or URL",
                        None,
                    );
                }
            }
        } else {
            return failure(
                heap,
                input,
                "url_type",
                "URL input should be a string or URL",
                None,
            );
        };
        if strict {
            return Err(RuntimeError::Unsupported(
                "strict native Pydantic URL syntax is not implemented",
            ));
        }
        let result = match parse(&text, self.preserve, false) {
            Ok(result) => result,
            Err(message) => {
                return failure(
                    heap,
                    input,
                    "url_parsing",
                    &format!("Input should be a valid URL, {message}"),
                    Some(message),
                );
            }
        };
        state.score.exactness = state.score.exactness.min(Exactness::Lax);
        Ok(Ok(allocate(
            heap,
            self.class,
            PydanticObject::Url(Rc::new(result)),
        )?))
    }

    pub(in crate::pydantic_core) fn serialize(
        &self,
        heap: &Heap,
        value: &Value,
        json: bool,
    ) -> RuntimeResult<Value> {
        if json && let Some(data) = from_value(heap, value)? {
            return Ok(Value::from(data.text(false)));
        }
        Ok(value.clone())
    }
}

fn failure(
    heap: &Heap,
    input: &Value,
    kind: &str,
    message: &str,
    context: Option<String>,
) -> NativeValidation {
    let context = context.map(|error| serde_json::json!({"error":error}));
    let value = context
        .as_ref()
        .map(|context| json::materialize(heap, context))
        .transpose()?
        .unwrap_or(Value::None);
    let error = NativeLineError::from(LineError {
        kind: kind.into(),
        msg: message.into(),
        loc: Vec::new(),
        input: Json::Null,
        ctx: context,
    });
    Ok(Err(vec![error.with_original(
        heap,
        input.clone(),
        value,
    )?]))
}
