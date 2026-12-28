//! Scalar Unicode substring methods. Python indexes count Unicode scalars;
//! lone-surrogate strings remain the Value::Unicode representation boundary.
use super::*;
use num_bigint::BigInt;

macro_rules! native_descriptor_method {
    ($function:ident,$name:literal)=>{
        fn $function(heap:&mut Heap,environment:Option<ObjectHandle>,call:BoundCall)->RuntimeResult<Value>{
            let receiver=heap.native_method_receiver(environment)?;
            let environment=heap.tuple(vec![receiver,Value::from($name)])?;
            let _environment=heap.root(Value::Object(environment))?;
            method(heap,Some(environment),call)
        }
    };
}
#[path="method_descriptors.rs"]
mod descriptors;
pub(super) use descriptors::initialize;

fn typename(heap: &Heap, value: &Value) -> RuntimeResult<String> {
    Ok(heap.type_metadata(heap.type_of(value)?)?.name)
}
fn index(heap: &Heap, value: &Value, slice: bool) -> RuntimeResult<isize> {
    let integer = match value {
        Value::Int(n) => n.clone(),
        Value::Bool(b) => u8::from(*b).into(),
        _ => {
            let Some(result) = invoke_special(heap, value, "__index__", &[])? else {
                return Err(RuntimeError::TypeError(if slice {
                    "slice indices must be integers or None or have an __index__ method".into()
                } else {
                    format!(
                        "'{}' object cannot be interpreted as an integer",
                        typename(heap, value)?
                    )
                }));
            };
            match result.get()? {
                Value::Int(n) => n,
                Value::Bool(b) => u8::from(b).into(),
                other => {
                    return Err(RuntimeError::TypeError(format!(
                        "__index__ returned non-int (type {})",
                        typename(heap, &other)?
                    )));
                }
            }
        }
    };
    match integer.to_isize() {
        Some(n) => Ok(n),
        None if slice => Ok(if integer < BigInt::from(0) {
            isize::MIN
        } else {
            isize::MAX
        }),
        None => Err(RuntimeError::OverflowError(
            "Python int too large to convert to C ssize_t".into(),
        )),
    }
}
fn arity(name: &str, n: usize, min: usize, max: usize) -> RuntimeResult<()> {
    if n < min {
        return Err(RuntimeError::TypeError(format!(
            "{name} expected at least {min} argument{}, got {n}",
            if min == 1 { "" } else { "s" }
        )));
    }
    if n > max {
        return Err(RuntimeError::TypeError(format!(
            "{name} expected at most {max} argument{}, got {n}",
            if max == 1 { "" } else { "s" }
        )));
    }
    Ok(())
}
fn text_argument(
    heap: &Heap,
    value: &Value,
    name: &str,
    number: usize,
) -> RuntimeResult<std::rc::Rc<str>> {
    match heap.native_unicode(value)? {
        Some(text) => Ok(text),
        None => Err(RuntimeError::TypeError(format!(
            "{name}() argument {number} must be str, not {}",
            typename(heap, value)?
        ))),
    }
}
fn bounds(heap: &Heap, args: &[Value], length: usize) -> RuntimeResult<(usize, usize, bool)> {
    let mut start = match args.get(1) {
        None | Some(Value::None) => 0,
        Some(value) => index(heap, value, true)?,
    };
    let mut end = match args.get(2) {
        None | Some(Value::None) => length as isize,
        Some(value) => index(heap, value, true)?,
    };
    if start < 0 {
        start = start.saturating_add(length as isize).max(0);
    }
    if end < 0 {
        end = end.saturating_add(length as isize).max(0);
    }
    let past = start as usize > length;
    Ok((
        (start as usize).min(length),
        (end as usize).min(length),
        past,
    ))
}
fn offsets(text: &str) -> Vec<usize> {
    text.char_indices()
        .map(|(index, _)| index)
        .chain(std::iter::once(text.len()))
        .collect()
}
/// CPython 3.14's Unicode 16 whitespace predicate, including its four ASCII
/// information separators which Rust's Unicode White_Space predicate omits.
pub(super) fn whitespace(c: char) -> bool {
    matches!(c as u32,0x09..=0x0d|0x1c..=0x20|0x85|0xa0|0x1680|0x2000..=0x200a|0x2028..=0x2029|0x202f|0x205f|0x3000)
}
pub(super) fn strip<'a>(text: &'a str, method: &str, characters: Option<&str>) -> &'a str {
    let predicate = |c| characters.map_or_else(|| whitespace(c), |chars| chars.contains(c));
    match method {
        "lstrip" => text.trim_start_matches(predicate),
        "rstrip" => text.trim_end_matches(predicate),
        _ => text.trim_matches(predicate),
    }
}
fn split_whitespace(text: &str, limit: usize, reverse: bool) -> Vec<String> {
    let chars = text.chars().collect::<Vec<_>>();
    let offsets = offsets(text);
    let mut result = Vec::new();
    if !reverse {
        let mut pos = 0;
        while pos < chars.len() && whitespace(chars[pos]) {
            pos += 1;
        }
        while pos < chars.len() {
            if result.len() == limit {
                result.push(text[offsets[pos]..].into());
                break;
            }
            let start = pos;
            while pos < chars.len() && !whitespace(chars[pos]) {
                pos += 1;
            }
            result.push(text[offsets[start]..offsets[pos]].into());
            while pos < chars.len() && whitespace(chars[pos]) {
                pos += 1;
            }
        }
    } else {
        let mut pos = chars.len();
        while pos > 0 && whitespace(chars[pos - 1]) {
            pos -= 1;
        }
        while pos > 0 {
            if result.len() == limit {
                result.push(text[..offsets[pos]].into());
                break;
            }
            let end = pos;
            while pos > 0 && !whitespace(chars[pos - 1]) {
                pos -= 1;
            }
            result.push(text[offsets[pos]..offsets[end]].into());
            while pos > 0 && whitespace(chars[pos - 1]) {
                pos -= 1;
            }
        }
        result.reverse();
    }
    result
}
fn keyword(call: &BoundCall, name: &str) -> Option<Value> {
    call.varkw
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.clone())
}
fn method(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let environment = heap.tuple_items(environment.unwrap())?;
    let text_value=heap.native_unicode(&environment[0])?.expect("native Unicode method receiver");
    let text=text_value.as_ref();
    let Value::Unicode(name) = &environment[1] else {
        unreachable!()
    };
    let name = name.as_ref();
    let args = &call.varargs;
    if !matches!(name, "replace" | "split" | "rsplit") && !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "str.{name}() takes no keyword arguments"
        )));
    }
    match name {
        "startswith" | "endswith" => {
            arity(name, args.len(), 1, 3)?;
            let offsets = offsets(text);
            let (start, end, past) = bounds(heap, args, offsets.len() - 1)?;
            let candidates = match &args[0] {
                value if heap.native_unicode(value)?.is_some() => vec![args[0].clone()],
                Value::Object(handle) if heap.kind(*handle)? == ObjectKind::Tuple => {
                    heap.tuple_items(*handle)?
                }
                other => {
                    return Err(RuntimeError::TypeError(format!(
                        "{name} first arg must be str or a tuple of str, not {}",
                        typename(heap, other)?
                    )));
                }
            };
            for candidate in candidates {
                let Some(candidate_text) = heap.native_unicode(&candidate)? else {
                    return Err(RuntimeError::TypeError(format!(
                        "tuple for {name} must only contain str, not {}",
                        typename(heap, &candidate)?
                    )));
                };
                if !past && start <= end {
                    let slice = &text[offsets[start]..offsets[end]];
                    if if name == "startswith" {
                        slice.starts_with(candidate_text.as_ref())
                    } else {
                        slice.ends_with(candidate_text.as_ref())
                    } {
                        return Ok(Value::Bool(true));
                    }
                }
            }
            Ok(Value::Bool(false))
        }
        "find" | "rfind" | "index" | "rindex" | "count" => {
            arity(name, args.len(), 1, 3)?;
            let needle = text_argument(heap, &args[0], name, 1)?;
            let offsets = offsets(text);
            let (start, end, past) = bounds(heap, args, offsets.len() - 1)?;
            let slice = if !past && start <= end {
                Some(&text[offsets[start]..offsets[end]])
            } else {
                None
            };
            if name == "count" {
                return Ok(Value::Int(
                    slice
                        .map_or(0, |slice| slice.matches(needle.as_ref()).count())
                        .into(),
                ));
            }
            let found = slice
                .and_then(|slice| {
                    if matches!(name, "rfind" | "rindex") {
                        slice.rfind(needle.as_ref())
                    } else {
                        slice.find(needle.as_ref())
                    }
                })
                .map(|byte| start + text[offsets[start]..offsets[start] + byte].chars().count());
            match found {
                Some(found) => Ok(Value::Int(found.into())),
                None if matches!(name, "index" | "rindex") => {
                    Err(RuntimeError::ValueError("substring not found".into()))
                }
                None => Ok(Value::from(-1i64)),
            }
        }
        "replace" => {
            if args.len() < 2 {
                return Err(RuntimeError::TypeError(format!(
                    "replace() takes at least 2 positional arguments ({} given)",
                    args.len()
                )));
            }
            if args.len() > 3 {
                return Err(RuntimeError::TypeError(format!(
                    "replace() takes at most 3 positional arguments ({} given)",
                    args.len()
                )));
            }
            for (key, _) in &call.varkw {
                if key != "count" {
                    return Err(RuntimeError::TypeError(format!(
                        "replace() got an unexpected keyword argument '{key}'"
                    )));
                }
            }
            if args.len() == 3 && keyword(&call, "count").is_some() {
                return Err(RuntimeError::TypeError(
                    "replace() takes at most 3 arguments (4 given)".into(),
                ));
            }
            let old = text_argument(heap, &args[0], name, 1)?;
            let new = text_argument(heap, &args[1], name, 2)?;
            let count = args.get(2).cloned().or_else(|| keyword(&call, "count"));
            let count = match count {
                None => usize::MAX,
                Some(value) => {
                    let n = index(heap, &value, false)?;
                    if n < 0 { usize::MAX } else { n as usize }
                }
            };
            Ok(Value::from(text.replacen(old.as_ref(), new.as_ref(), count)))
        }
        "partition" | "rpartition" => {
            if args.len() != 1 {
                return Err(RuntimeError::TypeError(format!(
                    "str.{name}() takes exactly one argument ({} given)",
                    args.len()
                )));
            }
            let Value::Unicode(sep) = &args[0] else {
                return Err(RuntimeError::TypeError(format!(
                    "must be str, not {}",
                    typename(heap, &args[0])?
                )));
            };
            if sep.is_empty() {
                return Err(RuntimeError::ValueError("empty separator".into()));
            }
            let found = if name == "partition" {
                text.find(sep.as_ref())
            } else {
                text.rfind(sep.as_ref())
            };
            let values = match found {
                Some(index) => vec![
                    Value::from(text[..index].to_owned()),
                    args[0].clone(),
                    Value::from(text[index + sep.len()..].to_owned()),
                ],
                None if name == "partition" => {
                    vec![Value::Unicode(text_value.clone()), Value::from(""), Value::from("")]
                }
                None => vec![Value::from(""), Value::from(""), Value::Unicode(text_value.clone())],
            };
            Ok(Value::Object(heap.tuple(values)?))
        }
        "strip" | "lstrip" | "rstrip" => {
            arity(name, args.len(), 0, 1)?;
            let chars = match args.first() {
                None | Some(Value::None) => None,
                Some(value) if heap.native_unicode(value)?.is_some() => heap.native_unicode(value)?,
                _ => {
                    return Err(RuntimeError::TypeError(format!(
                        "{name} arg must be None or str"
                    )));
                }
            };
            Ok(Value::from(strip(text, name, chars.as_deref())))
        }
        "split" | "rsplit" => {
            if args.len() > 2 {
                return Err(RuntimeError::TypeError(format!(
                    "{name}() takes at most 2 arguments ({} given)",
                    args.len()
                )));
            }
            for (key, _) in &call.varkw {
                if !matches!(key.as_str(), "sep" | "maxsplit") {
                    return Err(RuntimeError::TypeError(format!(
                        "{name}() got an unexpected keyword argument '{key}'"
                    )));
                }
            }
            for (i, key) in ["sep", "maxsplit"].into_iter().enumerate() {
                if args.len() > i && keyword(&call, key).is_some() {
                    return Err(RuntimeError::TypeError(format!(
                        "argument for {name}() given by name ('{key}') and position ({})",
                        i + 1
                    )));
                }
            }
            let sep = args
                .first()
                .cloned()
                .or_else(|| keyword(&call, "sep"))
                .unwrap_or(Value::None);
            let maxsplit = args.get(1).cloned().or_else(|| keyword(&call, "maxsplit"));
            let limit = match maxsplit {
                None => usize::MAX,
                Some(value) => {
                    let n = index(heap, &value, false)?;
                    if n < 0 { usize::MAX } else { n as usize }
                }
            };
            let separator=if matches!(sep,Value::None){None}else{
                match heap.native_unicode(&sep)? {
                    Some(text)=>Some(text),
                    None=>return Err(RuntimeError::TypeError(format!("must be str or None, not {}",typename(heap,&sep)?))),
                }
            };
            let result = match separator {
                None => split_whitespace(text, limit, name == "rsplit"),
                Some(sep) => {
                    if sep.is_empty() {
                        return Err(RuntimeError::ValueError("empty separator".into()));
                    }
                    let count = limit.saturating_add(1);
                    if name == "rsplit" {
                        let mut parts = text
                            .rsplitn(count, sep.as_ref())
                            .map(str::to_owned)
                            .collect::<Vec<_>>();
                        parts.reverse();
                        parts
                    } else {
                        text.splitn(count, sep.as_ref())
                            .map(str::to_owned)
                            .collect()
                    }
                }
            };
            Ok(Value::Object(
                heap.list(result.into_iter().map(Value::from).collect())?,
            ))
        }
        _ => unreachable!(),
    }
}
pub(super) fn attribute(
    heap: &Heap,
    receiver: &Value,
    name: &str,
) -> RuntimeResult<Option<RootGuard>> {
    if !matches!(
        name,
        "startswith"
            | "endswith"
            | "find"
            | "rfind"
            | "index"
            | "rindex"
            | "count"
            | "replace"
            | "partition"
            | "rpartition"
            | "strip"
            | "lstrip"
            | "rstrip"
            | "split"
            | "rsplit"
    ) {
        return Ok(None);
    }
    let _receiver = heap.root(receiver.clone())?;
    let environment = heap.tuple(vec![receiver.clone(), Value::from(name)])?;
    let _environment = heap.root(Value::Object(environment))?;
    let function = heap.builtin_function(NativeFunction {
        code: method,
        environment: Some(environment),
        metadata: FunctionMetadata {
            name: name.into(),
            qualname: format!("str.{name}"),
            module: "builtins".into(),
            signature: Signature {
                varargs: Some("args".into()),
                varkw: Some("kwargs".into()),
                ..Default::default()
            },
            ..Default::default()
        },
    })?;
    heap.bind_builtin_receiver(function, receiver.clone())?;
    heap.set_function_attribute(function, "__module__", Value::None)?;
    heap.root(Value::Object(function)).map(Some)
}
