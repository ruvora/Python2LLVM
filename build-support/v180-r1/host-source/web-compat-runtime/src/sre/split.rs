//! Split with the original Python re compiler's native regex match plan.
use super::scan::{MatchCursor, SearchText};
use super::*;

pub(super) fn pattern_split(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let count = call.varargs.len() + call.varkw.len();
    if count > 2 {
        let kind = if call.varargs.is_empty() { "keyword arguments" } else { "arguments" };
        return Err(RuntimeError::TypeError(format!("split() takes at most 2 {kind} ({count} given)")));
    }
    if call.varargs.is_empty() && !call.varkw.iter().any(|(name, _)| name == "string") {
        return Err(RuntimeError::TypeError("split() missing required argument 'string' (pos 1)".into()));
    }
    let args = arguments(&call, &["string", "maxsplit"], 1, "split")?;
    let maxsplit = match &args[1] {
        Some(value) => integer(heap, value)?.to_isize().ok_or_else(|| {
            RuntimeError::OverflowError("Python int too large to convert to C ssize_t".into())
        })?,
        None => 0,
    };
    let pattern = heap.regex_pattern_info(receiver(heap, environment)?)?;
    let subject = SearchText::new(heap, &pattern, args[0].as_ref().expect("split string"))?;
    let limit = if maxsplit == 0 { usize::MAX } else { maxsplit.max(0) as usize };
    let mut cursor = MatchCursor::new(0, subject.len());
    let mut previous = 0;
    let mut parts = Vec::new();
    for _ in 0..limit {
        let Some(found) = cursor.next(&pattern.plan, subject.units())? else { break };
        let (start, end) = found.span;
        parts.push(subject.value(previous, start));
        for group in found.marks.chunks_exact(2) {
            let captured = match (group[0], group[1]) {
                (Some(start), Some(end)) => subject.value(start, end),
                _ => Value::None,
            };
            parts.push(captured);
        }
        previous = end;
    }
    parts.push(subject.value(previous, subject.len()));
    Ok(Value::Object(heap.list(parts)?))
}
