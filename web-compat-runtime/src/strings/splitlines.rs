use crate::{BoundCall, Heap, ObjectHandle, RuntimeError, RuntimeResult, Value, truthy};

pub(super) fn initialize(heap: &Heap, class: ObjectHandle) -> RuntimeResult<()> {
    let descriptor = heap.method_descriptor(
        class,
        "splitlines",
        Some("Return a list of the lines in the string, breaking at line boundaries."),
        splitlines,
    )?;
    heap.set_attr(class, "splitlines", Value::Object(descriptor))
}

fn splitlines(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let positional = call.varargs.len();
    let keywords = call.varkw.len();
    if positional + keywords > 1 {
        let kind = if positional == 0 {
            "keyword argument"
        } else {
            "argument"
        };
        return Err(RuntimeError::TypeError(format!(
            "splitlines() takes at most 1 {kind} ({} given)",
            positional + keywords
        )));
    }
    let keepends = match call.varkw.first() {
        Some((name, value)) if name == "keepends" => Some(value),
        Some((name, _)) => {
            return Err(RuntimeError::TypeError(format!(
                "splitlines() got an unexpected keyword argument '{name}'"
            )));
        }
        None => call.varargs.first(),
    }
    .map(|value| truthy(heap, value))
    .transpose()?
    .unwrap_or(false);
    let receiver = heap.native_method_receiver(env)?;
    let text = heap
        .native_unicode(&receiver)?
        .expect("validated str receiver");
    let mut lines = Vec::new();
    let mut start = 0;
    let mut characters = text.char_indices().peekable();
    while let Some((offset, character)) = characters.next() {
        // Python line boundaries are distinct from the whitespace predicate.
        if !matches!(
            character,
            '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{1c}'
                ..='\u{1e}' | '\u{85}' | '\u{2028}' | '\u{2029}'
        ) {
            continue;
        }
        let mut end = offset + character.len_utf8();
        if character == '\r' && matches!(characters.peek(), Some((_, '\n'))) {
            characters.next();
            end += 1;
        }
        lines.push(Value::from(
            &text[start..if keepends { end } else { offset }],
        ));
        start = end;
    }
    if start < text.len() {
        lines.push(if start == 0 && matches!(receiver, Value::Unicode(_)) {
            receiver
        } else {
            Value::from(&text[start..])
        });
    }
    Ok(Value::Object(heap.list(lines)?))
}
