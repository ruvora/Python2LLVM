//! Streaming Unicode printf-style formatting over actual native values.
//! Semantics are checked against CPython 3.14, Objects/unicodeobject.c.
//! Numeric digit rendering reuses the pinned pure Rust rustpython-format crate;
//! this parser does not evaluate source, bytecode, or arbitrary format code.
use crate::{BuiltinType, Heap, ObjectKind, RootGuard, RuntimeError, RuntimeResult, Value};
use num_bigint::BigInt;
use num_traits::{FromPrimitive, ToPrimitive};
use rustpython_format::cformat::CFormatSpec;
use std::str::FromStr;

fn type_name(heap: &Heap, value: &Value) -> RuntimeResult<String> {
    Ok(heap.type_metadata(heap.type_of(value)?)?.name)
}
fn qualified_type_name(heap: &Heap, value: &Value) -> RuntimeResult<String> {
    let class = heap.type_of(value)?;
    let metadata = heap.type_metadata(class)?;
    let name = heap.type_qualname(class)?;
    Ok(
        if metadata.module == "builtins" || metadata.module == "__main__" {
            name
        } else {
            format!("{}.{name}", metadata.module)
        },
    )
}
fn error(message: &str) -> RuntimeError {
    RuntimeError::TypeError(message.into())
}
fn integer(value: &Value) -> Option<BigInt> {
    match value {
        Value::Int(n) => Some(n.clone()),
        Value::Bool(b) => Some(u8::from(*b).into()),
        _ => None,
    }
}
fn slot(heap: &Heap, value: &Value, name: &str) -> RuntimeResult<Option<RootGuard>> {
    // Shared checked type-slot binding distinguishes a missing method from a
    // present None method, without reading an instance's shadow attribute.
    crate::async_protocol::invoke_async_special(heap, value, name, &[])
}
fn index(heap: &Heap, value: &Value) -> RuntimeResult<Option<BigInt>> {
    if let Some(n) = integer(value) {
        return Ok(Some(n));
    }
    match slot(heap, value, "__index__")? {
        None => Ok(None),
        Some(result) => {
            let value = result.get()?;
            match integer(&value) {
                Some(n) => Ok(Some(n)),
                None => Err(RuntimeError::TypeError(format!(
                    "__index__ returned non-int (type {})",
                    type_name(heap, &value)?
                ))),
            }
        }
    }
}
fn decimal(heap: &Heap, value: &Value) -> RuntimeResult<Option<BigInt>> {
    if let Some(n) = integer(value) {
        return Ok(Some(n));
    }
    if let Value::Float(n) = value {
        if n.is_nan() {
            return Err(RuntimeError::ValueError(
                "cannot convert float NaN to integer".into(),
            ));
        }
        if n.is_infinite() {
            return Err(RuntimeError::OverflowError(
                "cannot convert float infinity to integer".into(),
            ));
        }
        return Ok(BigInt::from_f64(n.trunc()));
    }
    if let Some(result) = slot(heap, value, "__int__")? {
        let result = result.get()?;
        return match integer(&result) {
            Some(n) => Ok(Some(n)),
            None => Err(RuntimeError::TypeError(format!(
                "__int__ returned non-int (type {})",
                type_name(heap, &result)?
            ))),
        };
    }
    index(heap, value)
}
fn number_error(heap: &Heap, value: &Value, kind: char) -> RuntimeResult<RuntimeError> {
    Ok(RuntimeError::TypeError(format!(
        "%{kind} format: {} is required, not {}",
        if "oxX".contains(kind) {
            "an integer"
        } else {
            "a real number"
        },
        type_name(heap, value)?
    )))
}
fn number(heap: &Heap, value: &Value, kind: char) -> RuntimeResult<BigInt> {
    let converted = if "oxX".contains(kind) {
        index(heap, value)
    } else {
        decimal(heap, value)
    };
    match converted {
        Ok(Some(n)) => Ok(n),
        Ok(None) => Err(number_error(heap, value, kind)?),
        Err(e) if heap.error_matches(&e, BuiltinType::TypeError)? => {
            if let RuntimeError::Raised(h) = e {
                heap.clear_exception(h)?;
            }
            Err(number_error(heap, value, kind)?)
        }
        Err(e) => Err(e),
    }
}
fn as_float(heap: &Heap, value: &Value) -> RuntimeResult<f64> {
    if let Value::Float(n) = value {
        return Ok(*n);
    }
    if let Some(n) = integer(value) {
        return n.to_f64().filter(|n| n.is_finite()).ok_or_else(|| {
            RuntimeError::OverflowError("int too large to convert to float".into())
        });
    }
    if let Some(result) = slot(heap, value, "__float__")? {
        return match result.get()? {
            Value::Float(n) => Ok(n),
            other => Err(RuntimeError::TypeError(format!(
                "{}.__float__ returned non-float (type {})",
                type_name(heap, value)?,
                type_name(heap, &other)?
            ))),
        };
    }
    match index(heap, value)? {
        Some(n) => n
            .to_f64()
            .filter(|n| n.is_finite())
            .ok_or_else(|| RuntimeError::OverflowError("int too large to convert to float".into())),
        None => Err(RuntimeError::TypeError(format!(
            "must be real number, not {}",
            type_name(heap, value)?
        ))),
    }
}
fn character(heap: &Heap, value: &Value) -> RuntimeResult<char> {
    if let Value::Unicode(s) = value {
        let mut chars = s.chars();
        if let Some(c) = chars.next() {
            if chars.next().is_none() {
                return Ok(c);
            }
        }
        return Err(RuntimeError::TypeError(format!(
            "%c requires an int or a unicode character, not a string of length {}",
            s.chars().count()
        )));
    }
    let n = match index(heap, value) {
        Ok(Some(n)) => n,
        Ok(None) => {
            return Err(RuntimeError::TypeError(format!(
                "%c requires an int or a unicode character, not {}",
                qualified_type_name(heap, value)?
            )));
        }
        Err(e) if heap.error_matches(&e, BuiltinType::TypeError)? => {
            if let RuntimeError::Raised(h) = e {
                heap.clear_exception(h)?;
            }
            return Err(RuntimeError::TypeError(format!(
                "%c requires an int or a unicode character, not {}",
                qualified_type_name(heap, value)?
            )));
        }
        Err(e) => return Err(e),
    };
    let point = n
        .to_u32()
        .filter(|n| *n <= 0x10ffff)
        .ok_or_else(|| RuntimeError::OverflowError("%c arg not in range(0x110000)".into()))?;
    char::from_u32(point).ok_or(RuntimeError::Unsupported(
        "surrogate characters require native Python string storage",
    ))
}

struct Arguments {
    current: RootGuard,
    tuple: Option<Vec<Value>>,
    position: usize,
}
impl Arguments {
    fn new(heap: &Heap, value: Value) -> RuntimeResult<Self> {
        let tuple = match value.object() {
            Some(h) if heap.kind(h)? == ObjectKind::Tuple => Some(heap.tuple_items(h)?),
            _ => None,
        };
        Ok(Self {
            current: heap.root(value)?,
            tuple,
            position: 0,
        })
    }
    fn next(&mut self) -> RuntimeResult<Value> {
        let value = match &self.tuple {
            Some(values) => values.get(self.position).cloned(),
            None if self.position == 0 => Some(self.current.get()?),
            _ => None,
        };
        let value = value.ok_or_else(|| error("not enough arguments for format string"))?;
        self.position += 1;
        Ok(value)
    }
    fn remaining(&self) -> bool {
        self.position < self.tuple.as_ref().map_or(1, Vec::len)
    }
    fn mapped(&mut self, heap: &Heap, value: Value) -> RuntimeResult<()> {
        self.current = heap.root(value)?;
        self.tuple = None;
        self.position = 0;
        Ok(())
    }
}
fn is_mapping(heap: &Heap, value: &Value) -> RuntimeResult<bool> {
    if matches!(value, Value::Unicode(_)) {
        return Ok(false);
    }
    if matches!(value, Value::Bytes(_)) {
        return Ok(true);
    }
    if let Some(h) = value.object() {
        match heap.kind(h)? {
            ObjectKind::Tuple => return Ok(false),
            ObjectKind::List
            | ObjectKind::Dict
            | ObjectKind::MappingProxy
            | ObjectKind::FrameLocalsProxy => return Ok(true),
            _ => {}
        }
    }
    match heap.special_class(value)? {
        Some(c) => Ok(heap.lookup_type_attr(c, "__getitem__")?.is_some()),
        None => Ok(false),
    }
}
#[derive(Default)]
struct Flags {
    left: bool,
    plus: bool,
    space: bool,
    alternate: bool,
    zero: bool,
}
fn digits(chars: &[char], pos: &mut usize, maximum: usize, message: &str) -> RuntimeResult<usize> {
    let mut value = 0usize;
    while let Some(c) = chars.get(*pos).filter(|c| c.is_ascii_digit()) {
        value = value
            .checked_mul(10)
            .and_then(|n| n.checked_add(*c as usize - '0' as usize))
            .filter(|n| *n <= maximum)
            .ok_or_else(|| RuntimeError::ValueError(message.into()))?;
        *pos += 1;
    }
    Ok(value)
}
fn star(args: &mut Arguments, precision: bool) -> RuntimeResult<isize> {
    let value = args.next()?;
    let n = integer(&value).ok_or_else(|| error("* wants int"))?;
    if precision {
        n.to_i32().map(|n| n as isize).ok_or_else(|| {
            RuntimeError::OverflowError("Python int too large to convert to C int".into())
        })
    } else {
        n.to_isize().ok_or_else(|| {
            RuntimeError::OverflowError("Python int too large to convert to C ssize_t".into())
        })
    }
}
fn allocation_limit(width: usize, precision: Option<usize>) -> RuntimeResult<()> {
    // Explicit finite native allocation boundary instead of unchecked utility
    // allocations or a narrowing cast that silently changes the requested size.
    if width > 1_000_000 || precision.is_some_and(|n| n > 1_000_000) {
        return Err(RuntimeError::Unsupported(
            "native percent formatting width/precision exceeds current allocation capacity",
        ));
    }
    Ok(())
}
fn pad(mut text: String, width: usize, flags: &Flags, numeric: bool) -> String {
    let extra = width.saturating_sub(text.chars().count());
    if extra == 0 {
        return text;
    }
    if flags.left {
        text.push_str(&" ".repeat(extra));
        return text;
    }
    if numeric && flags.zero {
        let sign = usize::from(text.starts_with(['+', '-', ' ']));
        let prefix = if ["0x", "0X", "0o"]
            .iter()
            .any(|prefix| text[sign..].starts_with(prefix))
        {
            2
        } else {
            0
        };
        text.insert_str(sign + prefix, &"0".repeat(extra));
        text
    } else {
        format!("{}{text}", " ".repeat(extra))
    }
}
fn render(
    heap: &Heap,
    value: &Value,
    kind: char,
    flags: &Flags,
    width: usize,
    precision: Option<usize>,
) -> RuntimeResult<String> {
    let (mut text, numeric) = match kind {
        's' => (crate::string_value(heap, value)?, false),
        'r' => (crate::representation_value(heap, value)?, false),
        'a' => (crate::ascii_value(heap, value)?, false),
        'c' => (character(heap, value)?.to_string(), false),
        'd' | 'i' | 'u' | 'o' | 'x' | 'X' => {
            let n = number(heap, value, kind)?;
            allocation_limit(width, precision)?;
            let mut spec = String::from("%");
            if flags.plus {
                spec.push('+');
            } else if flags.space {
                spec.push(' ');
            }
            if flags.alternate {
                spec.push('#');
            }
            if let Some(n) = precision {
                spec.push_str(&format!(".{n}"));
            }
            spec.push(kind);
            (
                CFormatSpec::from_str(&spec)
                    .expect("normalized numeric percent spec")
                    .format_number(&n),
                true,
            )
        }
        'e' | 'E' | 'f' | 'F' | 'g' | 'G' => {
            let n = as_float(heap, value)?;
            allocation_limit(width, precision)?;
            let mut spec = String::from("%");
            if flags.plus {
                spec.push('+');
            } else if flags.space {
                spec.push(' ');
            }
            if flags.alternate {
                spec.push('#');
            }
            if let Some(n) = precision {
                spec.push_str(&format!(".{n}"));
            }
            spec.push(kind);
            (
                CFormatSpec::from_str(&spec)
                    .expect("normalized floating percent spec")
                    .format_float(n),
                true,
            )
        }
        _ => unreachable!(),
    };
    if "sra".contains(kind) {
        if let Some(n) = precision {
            text = text.chars().take(n).collect();
        }
    }
    allocation_limit(width, None)?;
    Ok(pad(text, width, flags, numeric))
}

/// Unicode `%` formatting with actual tuple/mapping argument semantics.
/// Bytes/bytearray formatting and surrogate Unicode storage are separate,
/// explicitly unsupported capabilities, never coerced into this operation.
pub fn unicode_percent_format(
    heap: &Heap,
    format: &str,
    arguments: Value,
) -> RuntimeResult<String> {
    let _original = heap.root(arguments.clone())?;
    let mapping = is_mapping(heap, &arguments)?;
    let mut args = Arguments::new(heap, arguments.clone())?;
    let chars: Vec<char> = format.chars().collect();
    let mut pos = 0;
    let mut output = String::new();
    while let Some(c) = chars.get(pos).copied() {
        pos += 1;
        if c != '%' {
            output.push(c);
            continue;
        }
        if chars.get(pos) == Some(&'%') {
            output.push('%');
            pos += 1;
            continue;
        }
        if chars.get(pos) == Some(&'(') {
            if !mapping {
                return Err(error("format requires a mapping"));
            }
            pos += 1;
            let start = pos;
            let mut nesting = 1usize;
            while let Some(c) = chars.get(pos) {
                pos += 1;
                if *c == '(' {
                    nesting += 1;
                } else if *c == ')' {
                    nesting -= 1;
                    if nesting == 0 {
                        break;
                    }
                }
            }
            if nesting != 0 {
                return Err(RuntimeError::ValueError("incomplete format key".into()));
            }
            let key: String = chars[start..pos - 1].iter().collect();
            let value = crate::get_item(heap, arguments.clone(), Value::from(key))?;
            args.mapped(heap, value)?;
        }
        let mut flags = Flags::default();
        while let Some(c) = chars.get(pos) {
            match c {
                '-' => flags.left = true,
                '+' => flags.plus = true,
                ' ' => flags.space = true,
                '#' => flags.alternate = true,
                '0' => flags.zero = true,
                _ => break,
            }
            pos += 1;
        }
        let width = if chars.get(pos) == Some(&'*') {
            pos += 1;
            let n = star(&mut args, false)?;
            if n < 0 {
                flags.left = true;
            }
            n.unsigned_abs()
        } else {
            digits(&chars, &mut pos, isize::MAX as usize, "width too big")?
        };
        let precision = if chars.get(pos) == Some(&'.') {
            pos += 1;
            Some(if chars.get(pos) == Some(&'*') {
                pos += 1;
                star(&mut args, true)?.max(0) as usize
            } else {
                digits(&chars, &mut pos, i32::MAX as usize, "precision too big")?
            })
        } else {
            None
        };
        if chars.get(pos).is_some_and(|c| "hlL".contains(*c)) {
            pos += 1;
        }
        let kind = *chars
            .get(pos)
            .ok_or_else(|| RuntimeError::ValueError("incomplete format".into()))?;
        let conversion_index = pos;
        pos += 1;
        let value = args.next()?;
        let _value = heap.root(value.clone())?;
        if !"sradiuoxXeEfFgGc".contains(kind) {
            return Err(RuntimeError::ValueError(format!(
                "unsupported format character '{}' (0x{:x}) at index {}",
                if (31..=126).contains(&(kind as u32)) {
                    kind
                } else {
                    '?'
                },
                kind as u32,
                conversion_index
            )));
        }
        output.push_str(&render(heap, &value, kind, &flags, width, precision)?);
        if mapping && args.remaining() {
            return Err(error(
                "not all arguments converted during string formatting",
            ));
        }
    }
    if args.remaining() && !mapping {
        return Err(error(
            "not all arguments converted during string formatting",
        ));
    }
    Ok(output)
}
