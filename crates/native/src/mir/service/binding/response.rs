use super::{Issue, LocationItem, Rejection};
use serde::Serialize;
use serde_json::{Number, Value, ser::Formatter};
use std::io::{self, Write};

#[derive(Serialize)]
pub struct ResponseBytes {
    pub status: u16,
    pub content_type: Option<&'static str>,
    pub content_length: Option<usize>,
    pub body: Vec<u8>,
}

impl ResponseBytes {
    pub(in crate::mir::service) fn detail(status: u16, detail: &str) -> Result<Self, String> {
        Self::json(status, &Detail { detail })
    }

    pub(in crate::mir::service) fn json(
        status: u16,
        value: &impl Serialize,
    ) -> Result<Self, String> {
        let mut body = Vec::new();
        value
            .serialize(&mut serde_json::Serializer::with_formatter(
                &mut body,
                ResponseJson::default(),
            ))
            .map_err(|error| error.to_string())?;
        Ok(Self {
            status,
            content_type: Some("application/json"),
            content_length: Some(body.len()),
            body,
        })
    }

    #[cfg(feature = "service-runtime-http-client")]
    pub(crate) fn external_json(value: &Value) -> serde_json::Result<Vec<u8>> {
        external_json(value)
    }

    #[cfg(feature = "service-runtime-http-client")]
    pub(crate) fn external_detail(value: &Value) -> serde_json::Result<Vec<u8>> {
        external_json(&Detail { detail: value })
    }
}

#[cfg(feature = "service-runtime-http-client")]
fn external_json(value: &impl Serialize) -> serde_json::Result<Vec<u8>> {
    let mut body = Vec::new();
    value.serialize(&mut serde_json::Serializer::with_formatter(
        &mut body, ResponseJson { external: true },
    ))?;
    Ok(body)
}

#[derive(Serialize)]
struct Detail<T> {
    detail: T,
}

#[derive(Serialize)]
struct ValidationError<'a> {
    r#type: &'static str,
    loc: &'a [LocationItem],
    msg: String,
    input: &'a Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    ctx: Option<&'a Value>,
}

impl Rejection {
    /// Encode a validated HTTP rejection. Inputs outside the supported
    /// profile stay distinguishable from ordinary bad requests.
    pub fn response(&self) -> Result<Option<ResponseBytes>, String> {
        let response = match (self.status, self.detail.as_deref(), self.issues.as_slice()) {
            (None, _, []) => return Ok(None),
            (Some(400), Some(detail), []) => ResponseBytes::json(400, &Detail { detail })?,
            (Some(422), None, [_, ..]) => {
                let detail = self
                    .issues
                    .iter()
                    .map(|issue| {
                        Ok(ValidationError {
                            r#type: issue.code,
                            loc: &issue.loc,
                            msg: message(issue)?,
                            input: &issue.input,
                            ctx: issue.ctx.as_ref(),
                        })
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                ResponseBytes::json(422, &Detail { detail })?
            }
            _ => return Err("invalid Native HTTP rejection shape".into()),
        };
        Ok(Some(response))
    }
}

#[derive(Default)]
struct ResponseJson {
    #[cfg(feature = "service-runtime-http-client")]
    external: bool,
}

impl Formatter for ResponseJson {
    fn write_number_str<W: ?Sized + Write>(&mut self, out: &mut W, value: &str) -> io::Result<()> {
        if value.contains(['.', 'e', 'E']) {
            let number = value
                .parse::<f64>()
                .ok()
                .filter(|number| number.is_finite())
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "non-finite JSON number")
                })?;
            #[cfg(feature = "service-runtime-http-client")]
            if self.external {
                return crate::service_float::write_json_float(out, number);
            }
            // FastAPI returns the decoded numeric value, using Python's JSON
            // spelling for its f64. In particular, exponent signs are explicit.
            let rendered = format!("{number:?}");
            if let Some((significand, exponent)) = rendered.split_once('e') {
                let exponent: i32 = exponent
                    .parse()
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
                return write!(out, "{significand}e{exponent:+03}");
            }
            return out.write_all(rendered.as_bytes());
        }
        out.write_all(if value == "-0" {
            b"0"
        } else {
            value.as_bytes()
        })
    }
}

fn message(issue: &Issue) -> Result<String, String> {
    let fixed = match issue.code {
        "missing" => "Field required",
        "int_type" => "Input should be a valid integer",
        "int_parsing" => "Input should be a valid integer, unable to parse string as an integer",
        "int_from_float" => "Input should be a valid integer, got a number with a fractional part",
        "float_type" => "Input should be a valid number",
        "float_parsing" => "Input should be a valid number, unable to parse string as a number",
        "finite_number" => "Input should be a finite number",
        "bool_type" => "Input should be a valid boolean",
        "bool_parsing" => "Input should be a valid boolean, unable to interpret input",
        "string_type" => "Input should be a valid string",
        "list_type" => "Input should be a valid list",
        "model_attributes_type" => {
            "Input should be a valid dictionary or object to extract fields from"
        }
        "extra_forbidden" => "Extra inputs are not permitted",
        "json_invalid" => "JSON decode error",
        _ => return constraint_message(issue),
    };
    Ok(fixed.into())
}

fn constraint_message(issue: &Issue) -> Result<String, String> {
    let value = |key: &str| {
        issue
            .ctx
            .as_ref()
            .and_then(|ctx| ctx.get(key))
            .ok_or_else(|| format!("missing {key} context for {}", issue.code))
    };
    let bad_context = || format!("invalid context for {}", issue.code);
    let (key, comparison, unit) = match issue.code {
        "greater_than_equal" => ("ge", "greater than or equal to", ""),
        "greater_than" => ("gt", "greater than", ""),
        "less_than_equal" => ("le", "less than or equal to", ""),
        "less_than" => ("lt", "less than", ""),
        "multiple_of" => ("multiple_of", "a multiple of", ""),
        "string_too_short" => ("min_length", "at least", "character"),
        "string_too_long" => ("max_length", "at most", "character"),
        "too_short" => ("min_length", "at least", "item"),
        "too_long" => ("max_length", "at most", "item"),
        _ => return Err(format!("unknown Native validation issue {}", issue.code)),
    };
    let bound = value(key)?.as_number().ok_or_else(bad_context)?;
    if unit.is_empty() {
        return Ok(format!(
            "Input should be {comparison} {}",
            display_bound(bound)?
        ));
    }
    let length = bound.as_u64().ok_or_else(bad_context)?;
    let plural = if length == 1 { "" } else { "s" };
    if unit == "character" {
        return Ok(format!(
            "String should have {comparison} {length} {unit}{plural}"
        ));
    }
    let subject = value("field_type")?.as_str().ok_or_else(bad_context)?;
    let actual = match value("actual_length")? {
        Value::Null => "more".into(),
        number => number.as_u64().ok_or_else(bad_context)?.to_string(),
    };
    Ok(format!(
        "{subject} should have {comparison} {length} {unit}{plural} after validation, not {actual}"
    ))
}

fn display_bound(bound: &Number) -> Result<String, String> {
    if bound.is_f64() {
        return bound
            .as_f64()
            .filter(|value| value.is_finite())
            .map(|value| value.to_string())
            .ok_or_else(|| "invalid f64 validation bound".into());
    }
    Ok(bound.to_string())
}
