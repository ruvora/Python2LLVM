//! Eager matching over the native regex plan, without allocating Match objects.
use super::scan::{MatchCursor, SearchText};
use super::*;

pub(super) fn pattern_findall(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let count = call.varargs.len() + call.varkw.len();
    if count > 3 {
        let kind = if call.varargs.is_empty() {
            "keyword arguments"
        } else {
            "arguments"
        };
        return Err(RuntimeError::TypeError(format!(
            "findall() takes at most 3 {kind} ({count} given)"
        )));
    }
    if call.varargs.is_empty() && !call.varkw.iter().any(|(name, _)| name == "string") {
        return Err(RuntimeError::TypeError(
            "findall() missing required argument 'string' (pos 1)".into(),
        ));
    }
    let pattern = receiver(heap, environment)?;
    let arguments = arguments(&call, &["string", "pos", "endpos"], 1, "findall")?;
    let subject = arguments[0].as_ref().expect("required regex subject");
    let _roots = [
        heap.root(Value::Object(pattern))?,
        heap.root(subject.clone())?,
    ];
    let (position, endpos) = search_bounds(heap, &arguments)?;
    let info = heap.regex_pattern_info(pattern)?;
    let text = SearchText::new(heap, &info, &owned_subject(heap, subject)?)?;
    let position = (position.max(0) as usize).min(text.len());
    let endpos = (endpos.max(0) as usize).min(text.len());
    let mut cursor = MatchCursor::new(position, endpos);
    let result = heap.list(Vec::new())?;
    let _result = heap.root(Value::Object(result))?;
    let capture = |marks: &[Option<usize>]| match (marks[0], marks[1]) {
        (Some(start), Some(end)) => text.value(start, end),
        _ => text.value(0, 0),
    };
    while let Some(found) = cursor.next(&info.plan, text.units())? {
        let item = match info.groups {
            0 => text.value(found.span.0, found.span.1),
            1 => capture(&found.marks),
            _ => Value::Object(heap.tuple(found.marks.chunks_exact(2).map(capture).collect())?),
        };
        heap.list_append(result, item)?;
    }
    Ok(Value::Object(result))
}

fn owned_subject(heap: &Heap, value: &Value) -> RuntimeResult<Value> {
    if let Some(text) = heap.native_unicode(value)? {
        return Ok(Value::Unicode(text));
    }
    if let Some(bytes) = heap.native_bytes(value)? {
        return Ok(Value::Bytes(bytes));
    }
    if let Some(bytes) = crate::native_array::packed_bytes(heap, value)? {
        return Ok(Value::from(bytes));
    }
    if crate::bytearrays::has_byte_buffer(heap, value)? {
        match crate::bytearrays::buffer_bytes(heap, value) {
            Ok(bytes) => return Ok(Value::from(bytes.into_owned())),
            Err(RuntimeError::BufferError(_) | RuntimeError::ValueError(_)) => {}
            Err(error) => return Err(error),
        }
    }
    // Reuse the scanner's type error for objects without a contiguous buffer.
    Ok(value.clone())
}
