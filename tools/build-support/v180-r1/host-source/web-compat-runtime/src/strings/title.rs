//! Python titlecasing tracks immediately preceding cased characters and
//! applies contextual final sigma when lowercasing inside a word.
#[path = "title_data.rs"]
mod data;

use crate::{BoundCall, Heap, ObjectHandle, RuntimeError, RuntimeResult, Value};

pub(super) fn initialize(heap: &Heap, class: ObjectHandle) -> RuntimeResult<()> {
    let method = heap.method_descriptor(
        class,
        "title",
        Some("Return a version of the string where each word is titlecased."),
        title,
    )?;
    heap.set_attr(class, "title", Value::Object(method))
}

fn title(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "str.title() takes no keyword arguments".into(),
        ));
    }
    if !call.varargs.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "str.title() takes no arguments ({} given)",
            call.varargs.len()
        )));
    }
    let receiver = heap.native_method_receiver(environment)?;
    let text = heap
        .native_unicode(&receiver)?
        .expect("Unicode title receiver");
    let mut result = String::with_capacity(text.len());
    let mut previous_cased = false;
    for (offset, character) in text.char_indices() {
        if previous_cased {
            lowercase(&text, offset, character, &mut result);
        } else if let Some(mapping) = data::title_override(character) {
            result.push_str(mapping);
        } else {
            super::uppercase::push_upper(character, &mut result);
        }
        previous_cased = crate::sre::unicode_is_cased(character);
    }
    Ok(Value::from(result))
}

fn lowercase(text: &str, offset: usize, character: char, result: &mut String) {
    match character {
        '\u{130}' => result.push_str("i\u{307}"),
        '\u{3a3}' => {
            let before = text[..offset]
                .chars()
                .rev()
                .find(|&c| !data::case_ignorable(c));
            let after = text[offset + character.len_utf8()..]
                .chars()
                .find(|&c| !data::case_ignorable(c));
            if before.is_some_and(crate::sre::unicode_is_cased)
                && !after.is_some_and(crate::sre::unicode_is_cased)
            {
                result.push('\u{3c2}');
            } else {
                result.push('\u{3c3}');
            }
        }
        _ => result.push(crate::sre::unicode_simple_lower(character)),
    }
}
