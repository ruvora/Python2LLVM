use super::{
    ArgumentValue as Arg, Field, Issue, LocationItem, Options, Record, Rejection, Scalar, Shape,
    Type,
};
use serde_json::{Value, json};

type Bound = Result<Option<Arg>, Rejection>;

enum LocationPart<'a> {
    Name(&'a str),
    Index(usize),
}

/// Keep validation paths on the call stack until an issue needs an owned path.
pub(super) struct LocationPath<'a> {
    parent: Option<&'a LocationPath<'a>>,
    part: LocationPart<'a>,
}

impl<'a> LocationPath<'a> {
    pub(super) fn root(name: &'a str) -> Self {
        Self { parent: None, part: LocationPart::Name(name) }
    }

    pub(super) fn field<'b>(&'b self, name: &'b str) -> LocationPath<'b> {
        LocationPath { parent: Some(self), part: LocationPart::Name(name) }
    }

    fn index(&self, index: usize) -> LocationPath<'_> {
        LocationPath { parent: Some(self), part: LocationPart::Index(index) }
    }

    fn for_issue(&self) -> Vec<LocationItem> {
        let mut path = Vec::new();
        for node in std::iter::successors(Some(self), |node| node.parent) {
            path.push(match node.part {
                LocationPart::Name(name) => LocationItem::Name(name.into()),
                LocationPart::Index(index) => LocationItem::Index(index),
            });
        }
        path.reverse();
        path
    }
}

pub(super) struct Binder<'a> {
    records: &'a [Record],
    pub(super) issues: Vec<Issue>,
}

impl<'a> Binder<'a> {
    pub(super) fn new(records: &'a [Record]) -> Self {
        Self {
            records,
            issues: Vec::new(),
        }
    }

    pub(super) fn issue(
        &mut self,
        loc: &LocationPath<'_>,
        code: &'static str,
        raw: &Value,
        ctx: Option<Value>,
    ) {
        self.issues.push(Issue {
            loc: loc.for_issue(),
            code,
            input: raw.clone(),
            ctx,
        });
    }

    fn invalid(
        &mut self,
        loc: &LocationPath<'_>,
        code: &'static str,
        raw: &Value,
        ctx: Option<Value>,
    ) -> Bound {
        self.issue(loc, code, raw, ctx);
        Ok(None)
    }

    pub(super) fn field(
        &mut self,
        field: &Field,
        raw: Option<&Value>,
        options: Options,
        raw_is_bytes: bool,
        missing_input: Value,
        loc: &LocationPath<'_>,
    ) -> Bound {
        if let Some(raw) = raw {
            self.convert(&field.ty, raw, options, raw_is_bytes, loc)
        } else if let Some(default) = &field.default {
            Ok(Some(default.clone()))
        } else {
            self.invalid(loc, "missing", &missing_input, None)
        }
    }

    pub(super) fn convert(
        &mut self,
        ty: &Type,
        raw: &Value,
        options: Options,
        raw_is_bytes: bool,
        loc: &LocationPath<'_>,
    ) -> Bound {
        match ty.shape {
            Shape::Optional(_) if raw.is_null() => Ok(Some(Arg::Null)),
            Shape::Optional(ref inner) => self.convert(inner, raw, options, raw_is_bytes, loc),
            Shape::List(ref item) => self.list(ty, item, raw, options, loc),
            Shape::Record(index) => self.model(index, raw, loc),
            Shape::Scalar(scalar) => self.scalar(scalar, ty, raw, options, raw_is_bytes, loc),
        }
    }

    fn list(
        &mut self,
        ty: &Type,
        item: &Type,
        raw: &Value,
        options: Options,
        loc: &LocationPath<'_>,
    ) -> Bound {
        let Some(items) = raw.as_array() else {
            return self.invalid(loc, "list_type", raw, None);
        };
        if let Some(bound) = length_bound(ty, "max_length", |bound| items.len() as u64 > bound) {
            return self.invalid(loc, "too_long", raw,
                Some(json!({"field_type": "List", "max_length": bound, "actual_length": items.len()})));
        }
        let start = self.issues.len();
        let mut values = Vec::with_capacity(items.len());
        for (index, value) in items.iter().enumerate() {
            if let Some(value) = self.convert(item, value, options, false, &loc.index(index))? {
                values.push(value);
            }
        }
        if self.issues.len() != start {
            return Ok(None);
        }
        if let Some(bound) = length_bound(ty, "min_length", |bound| (values.len() as u64) < bound) {
            return self.invalid(loc, "too_short", raw,
                Some(json!({"field_type": "List", "min_length": bound, "actual_length": values.len()})));
        }
        Ok(Some(Arg::List(values)))
    }

    fn model(&mut self, index: usize, raw: &Value, loc: &LocationPath<'_>) -> Bound {
        let Some(object) = raw.as_object() else {
            return self.invalid(loc, "model_attributes_type", raw, None);
        };
        let record = &self.records[index];
        let start = self.issues.len();
        let mut fields = Vec::with_capacity(record.fields.len());
        for field in &record.fields {
            let field_path = loc.field(&field.key);
            let value = if let Some(value) = object.get(&field.key) {
                self.convert(&field.ty, value, Options::default(), false, &field_path)
            } else if let Some(default) = &field.default {
                Ok(Some(default.clone()))
            } else {
                self.invalid(&field_path, "missing", raw, None)
            };
            if let Some(value) = value? {
                fields.push(value);
            }
        }
        if record.forbid_extra {
            for (key, value) in object {
                if !record.fields.iter().any(|field| field.key == *key) {
                    self.issue(&loc.field(key), "extra_forbidden", value, None);
                }
            }
        }
        if self.issues.len() != start {
            return Ok(None);
        }
        Ok(Some(Arg::Record {
            model: record.symbol.clone(),
            fields,
        }))
    }

    fn scalar(
        &mut self,
        scalar: Scalar,
        ty: &Type,
        raw: &Value,
        options: Options,
        raw_is_bytes: bool,
        loc: &LocationPath<'_>,
    ) -> Bound {
        let source = match scalar {
            Scalar::String => {
                let Some(text) = raw.as_str().filter(|_| !options.strict || !raw_is_bytes) else {
                    return self.invalid(loc, "string_type", raw, None);
                };
                if ty.constraints.is_empty() {
                    return Ok(Some(Arg::Str(text.into())));
                }
                let length = text.chars().count() as u64;
                if let Some(bound) = length_bound(ty, "min_length", |bound| length < bound) {
                    return self.invalid(
                        loc,
                        "string_too_short",
                        raw,
                        Some(json!({"min_length": bound})),
                    );
                }
                if let Some(bound) = length_bound(ty, "max_length", |bound| length > bound) {
                    return self.invalid(
                        loc,
                        "string_too_long",
                        raw,
                        Some(json!({"max_length": bound})),
                    );
                }
                return Ok(Some(Arg::Str(text.into())));
            }
            Scalar::Bool => boolean(raw, options.strict).map(Arg::Bool),
            Scalar::Int => integer(raw, options.strict).map(Arg::I64),
            Scalar::Float => float(raw, options).map(Arg::F64),
        };
        let number = match source {
            Ok(value) => value,
            Err(Conversion::Invalid(code)) => return self.invalid(loc, code, raw, None),
            Err(Conversion::Unsupported(domain)) => {
                return Err(Rejection::unsupported(format!(
                    "value is outside the Native {domain} domain"
                )));
            }
        };
        if ty.constraints.is_empty() {
            return Ok(Some(number));
        }
        for (kind, code) in [
            ("multiple_of", "multiple_of"),
            ("le", "less_than_equal"),
            ("lt", "less_than"),
            ("ge", "greater_than_equal"),
            ("gt", "greater_than"),
        ] {
            if let Some(bound) = ty
                .constraints
                .iter()
                .find(|constraint| constraint.kind == kind)
            {
                let invalid = match number {
                    Arg::I64(value) => {
                        let limit = bound.value.as_i64().expect("checked i64 bound");
                        if kind == "multiple_of" {
                            i128::from(value) % i128::from(limit) != 0
                        } else {
                            violates(kind, value, limit)
                        }
                    }
                    Arg::F64(value) => violates(
                        kind,
                        value,
                        bound.value.as_f64().expect("checked f64 bound"),
                    ),
                    _ => false,
                };
                if invalid {
                    let limit = match number {
                        Arg::F64(_) => json!(bound.value.as_f64()),
                        _ => Value::Number(bound.value.clone()),
                    };
                    return self.invalid(loc, code, raw, Some(json!({(kind): limit})));
                }
            }
        }
        Ok(Some(number))
    }
}

fn length_bound(ty: &Type, kind: &str, fails: impl FnOnce(u64) -> bool) -> Option<u64> {
    ty.constraints
        .iter()
        .find(|bound| bound.kind == kind)
        .and_then(|bound| bound.value.as_u64())
        .filter(|&value| fails(value))
}

fn violates<T: PartialOrd>(kind: &str, value: T, limit: T) -> bool {
    match kind {
        "le" => value > limit,
        "lt" => value >= limit,
        "ge" => value < limit,
        "gt" => value <= limit,
        _ => unreachable!("checked numeric constraint"),
    }
}

enum Conversion {
    Invalid(&'static str),
    Unsupported(&'static str),
}

fn boolean(raw: &Value, strict: bool) -> Result<bool, Conversion> {
    if let Some(value) = raw.as_bool() {
        return Ok(value);
    }
    if strict {
        return Err(Conversion::Invalid("bool_type"));
    }
    if let Some(value) = raw.as_str() {
        return match value.to_lowercase().as_str() {
            "1" | "on" | "t" | "true" | "y" | "yes" => Ok(true),
            "0" | "off" | "f" | "false" | "n" | "no" => Ok(false),
            _ => Err(Conversion::Invalid("bool_parsing")),
        };
    }
    if let Some(number) = raw.as_number() {
        if number.is_f64() && number.as_f64().is_none_or(|number| number.fract() != 0.0) {
            return Err(Conversion::Invalid("bool_type"));
        }
        return match number.as_f64() {
            Some(1.0) => Ok(true),
            Some(0.0) => Ok(false),
            _ => Err(Conversion::Invalid("bool_parsing")),
        };
    }
    Err(Conversion::Invalid("bool_type"))
}

fn integer(raw: &Value, strict: bool) -> Result<i64, Conversion> {
    if let Some(number) = raw.as_number() {
        if !number.is_f64() {
            return number.as_i64().ok_or(Conversion::Unsupported("i64"));
        }
        if !strict {
            let value = number
                .as_f64()
                .ok_or(Conversion::Unsupported("finite f64"))?;
            if value.fract() != 0.0 {
                return Err(Conversion::Invalid("int_from_float"));
            }
            if value < i64::MIN as f64 || value >= -(i64::MIN as f64) {
                return Err(Conversion::Unsupported("i64"));
            }
            return Ok(value as i64);
        }
    }
    if !strict {
        if let Some(value) = raw.as_bool() {
            return Ok(i64::from(value));
        }
        if let Some(text) = raw.as_str() {
            return parse_integer(text);
        }
    }
    Err(Conversion::Invalid("int_type"))
}

fn parse_integer(text: &str) -> Result<i64, Conversion> {
    let token = text.trim();
    if let Ok(value) = token.parse::<i64>() {
        return Ok(value);
    }
    let mut negative = token.starts_with('-');
    let digits = token.strip_prefix(['+', '-']).unwrap_or(token);
    let mut whole = digits;
    if let Some((prefix, fraction)) = digits.split_once('.') {
        if fraction.is_empty() || !fraction.bytes().all(|digit| digit == b'0') {
            return Err(Conversion::Invalid("int_parsing"));
        }
        whole = prefix;
    }
    if whole.is_empty() || whole.ends_with('_') {
        return Err(Conversion::Invalid("int_parsing"));
    }
    if whole.starts_with('0') {
        whole = whole.trim_start_matches(['0', '_']);
        if whole.is_empty() {
            whole = "0";
        }
        if !negative && whole.starts_with('-') {
            negative = true;
            whole = whole[1..].strip_prefix('_').unwrap_or(&whole[1..]);
            if whole.starts_with('0') && whole != "0" {
                return Err(Conversion::Invalid("int_parsing"));
            }
        }
    }
    let mut value = 0i64;
    let mut overflow = false;
    for part in whole.split('_') {
        if part.is_empty() || !part.bytes().all(|digit| digit.is_ascii_digit()) {
            return Err(Conversion::Invalid("int_parsing"));
        }
        for byte in part.bytes() {
            let digit = i64::from(byte - b'0');
            if let Some(next) = value
                .checked_mul(10)
                .and_then(|value| value.checked_sub(digit))
            {
                value = next;
            } else {
                overflow = true;
            }
        }
    }
    if overflow {
        return Err(Conversion::Unsupported("i64"));
    }
    if negative {
        Ok(value)
    } else {
        value.checked_neg().ok_or(Conversion::Unsupported("i64"))
    }
}

fn float(raw: &Value, options: Options) -> Result<f64, Conversion> {
    let number = if let Some(value) = raw.as_number() {
        value
            .as_f64()
            .ok_or(Conversion::Unsupported("finite f64"))?
    } else if options.strict {
        return Err(Conversion::Invalid("float_type"));
    } else if let Some(value) = raw.as_bool() {
        f64::from(u8::from(value))
    } else if let Some(text) = raw.as_str() {
        let token = text.trim();
        let separators = token.contains('_');
        if !token.is_ascii()
            || token.starts_with('_')
            || token.ends_with('_')
            || token.contains("__")
            || (separators && token != text)
        {
            return Err(Conversion::Invalid("float_parsing"));
        }
        let parsed = if separators {
            token.replace('_', "").parse::<f64>()
        } else {
            token.parse::<f64>()
        };
        parsed.map_err(|_| Conversion::Invalid("float_parsing"))?
    } else {
        return Err(Conversion::Invalid("float_type"));
    };
    if number.is_finite() {
        Ok(number)
    } else if !options.allow_inf_nan {
        Err(Conversion::Invalid("finite_number"))
    } else {
        Err(Conversion::Unsupported("finite f64"))
    }
}
