//! Tabs advance by Unicode code-point columns, resetting only at CR and LF.
use crate::*;
use num_traits::ToPrimitive;

pub(super) fn initialize(heap: &Heap, class: ObjectHandle) -> RuntimeResult<()> {
    let descriptor = heap.method_descriptor(
        class,
        "expandtabs",
        Some("Expand tabs to spaces at tab stops, using a default width of eight."),
        expandtabs,
    )?;
    heap.set_attr(class, "expandtabs", Value::Object(descriptor))
}

fn width(heap: &Heap, call: &BoundCall) -> RuntimeResult<usize> {
    let supplied = call.varargs.len() + call.varkw.len();
    if supplied > 1 {
        let kind = if call.varargs.is_empty() {
            "keyword argument"
        } else {
            "argument"
        };
        return Err(RuntimeError::TypeError(format!(
            "expandtabs() takes at most 1 {kind} ({supplied} given)"
        )));
    }
    let value = match call.varkw.first() {
        Some((name, value)) if name == "tabsize" => Some(value),
        Some((name, _)) => {
            return Err(RuntimeError::TypeError(format!(
                "expandtabs() got an unexpected keyword argument '{name}'"
            )));
        }
        None => call.varargs.first(),
    };
    let Some(value) = value else { return Ok(8) };
    let Value::Int(integer) = native_operator_index(heap, value)? else {
        unreachable!("native index produces an exact int")
    };
    let value = integer.to_i32().ok_or_else(|| {
        RuntimeError::OverflowError("Python int too large to convert to C int".into())
    })?;
    Ok(value.max(0) as usize)
}

fn checked_add(left: usize, right: usize) -> RuntimeResult<usize> {
    left.checked_add(right)
        .filter(|&sum| sum <= isize::MAX as usize)
        .ok_or_else(|| RuntimeError::OverflowError("new string is too long".into()))
}

fn expandtabs(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let width = width(heap, &call)?;
    let receiver = heap.native_method_receiver(environment)?;
    let text = heap
        .native_unicode(&receiver)?
        .ok_or_else(|| RuntimeError::TypeError("str descriptor requires Unicode data".into()))?;
    let mut bytes = 0;
    let mut points = 0;
    let mut column = 0;
    let mut found = false;
    for character in text.chars() {
        if character == '\t' {
            found = true;
            let spaces = if width == 0 {
                0
            } else {
                width - column % width
            };
            column = checked_add(column, spaces)?;
            points = checked_add(points, spaces)?;
            bytes = checked_add(bytes, spaces)?;
        } else {
            points = checked_add(points, 1)?;
            bytes = checked_add(bytes, character.len_utf8())?;
            column = if matches!(character, '\r' | '\n') {
                0
            } else {
                checked_add(column, 1)?
            };
        }
    }
    if !found {
        return Ok(if matches!(receiver, Value::Unicode(_)) {
            Value::Unicode(text)
        } else {
            Value::from(text.to_string())
        });
    }
    let mut output = String::new();
    if output.try_reserve_exact(bytes).is_err() {
        let error = heap.builtin_exception(BuiltinType::MemoryError, Vec::new(), None)?;
        return Err(heap.raise(error)?);
    }
    column = 0;
    for character in text.chars() {
        if character == '\t' {
            let spaces = if width == 0 {
                0
            } else {
                width - column % width
            };
            output.extend(std::iter::repeat_n(' ', spaces));
            column += spaces;
        } else {
            output.push(character);
            column = if matches!(character, '\r' | '\n') {
                0
            } else {
                column + 1
            };
        }
    }
    Ok(Value::from(output))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_count_code_points_and_only_cr_lf_reset_the_column() -> RuntimeResult<()> {
        let mut heap = Heap::new();
        let cases: [(&str, i64, &str); 5] = [
            ("é\t한\t🙂\t", 4, "é   한   🙂   "),
            ("a\r\tX\n\tY", 3, "a\r   X\n   Y"),
            ("a\u{2028}\tX", 4, "a\u{2028}  X"),
            ("a\t\tb", 0, "ab"),
            ("a\t\tb", -2, "ab"),
        ];
        for (source, width, expected) in cases {
            let method = heap.get_attribute(Value::from(source), "expandtabs")?;
            let mut args = CallArgs::default();
            args.keyword("tabsize", Value::from(width));
            assert_eq!(
                heap.call_value(method.get()?, args)?.get()?,
                Value::from(expected)
            );
        }
        assert!(matches!(
            checked_add(isize::MAX as usize, 1),
            Err(RuntimeError::OverflowError(_))
        ));
        Ok(())
    }
}
