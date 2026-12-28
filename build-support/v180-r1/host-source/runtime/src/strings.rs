use crate::list::{normalize_index, slice_indices};
use crate::{PyError, PyResult};

pub type Str = String;

pub fn str_concat(left: &str, right: &str) -> PyResult<String> {
    let capacity = left
        .len()
        .checked_add(right.len())
        .ok_or_else(PyError::overflow)?;
    let mut result = String::new();
    result.try_reserve(capacity).map_err(|error| {
        PyError::runtime(format!("cannot allocate concatenated string: {error}"))
    })?;
    result.push_str(left);
    result.push_str(right);
    Ok(result)
}

pub fn str_len(value: &str) -> PyResult<i64> {
    i64::try_from(value.chars().count()).map_err(|_| PyError::overflow())
}

/// Length of a positive, unit-stride slice without allocating the slice. Bounds
/// use unsigned integers because the compiler proves nonnegative literals.
#[inline]
pub fn str_slice_len_forward(value: &str, start: u64, stop: u64) -> PyResult<i64> {
    let count = usize::try_from(stop.saturating_sub(start)).unwrap_or(usize::MAX);
    let start = usize::try_from(start).unwrap_or(usize::MAX);
    i64::try_from(value.chars().skip(start).take(count).count()).map_err(|_| PyError::overflow())
}

pub fn str_get(value: &str, index: i64) -> PyResult<String> {
    let index = if index < 0 {
        normalize_index(index, value.chars().count())?
    } else {
        usize::try_from(index)
            .map_err(|_| PyError::new(crate::ErrorKind::IndexError, "index out of range"))?
    };
    value
        .chars()
        .nth(index)
        .map(|character| character.to_string())
        .ok_or_else(|| PyError::new(crate::ErrorKind::IndexError, "index out of range"))
}

pub fn str_iter(value: &str) -> StrIter {
    StrIter {
        value: value.to_owned(),
        offset: 0,
    }
}

pub struct StrIter {
    value: String,
    offset: usize,
}

impl Iterator for StrIter {
    type Item = PyResult<String>;

    fn next(&mut self) -> Option<Self::Item> {
        let character = self.value[self.offset..].chars().next()?;
        self.offset += character.len_utf8();
        Some(Ok(character.to_string()))
    }
}

pub fn str_slice(
    value: &str,
    start: Option<i64>,
    stop: Option<i64>,
    step: Option<i64>,
) -> PyResult<String> {
    let length = value.chars().count();
    let mut indices = slice_indices(length, start, stop, step)?;
    let count = indices.len();
    let Some(first) = indices.next() else {
        return Ok(String::new());
    };
    let step = step.unwrap_or(1);
    if step == 1 {
        // A forward contiguous scalar slice is also a contiguous UTF-8 byte
        // range. Find its boundaries and allocate only the result string.
        let mut characters = value.char_indices();
        let start = characters
            .nth(first)
            .map(|(offset, _)| offset)
            .unwrap_or(value.len());
        let end = characters
            .nth(count - 1)
            .map(|(offset, _)| offset)
            .unwrap_or(value.len());
        return Ok(value[start..end].to_owned());
    }
    let stride = usize::try_from(i128::from(step).abs()).map_err(|_| PyError::overflow())?;
    if step > 0 {
        Ok(value
            .chars()
            .skip(first)
            .step_by(stride)
            .take(count)
            .collect())
    } else {
        Ok(value
            .chars()
            .rev()
            .skip(length - 1 - first)
            .step_by(stride)
            .take(count)
            .collect())
    }
}

pub fn str_repeat(value: &str, count: i64) -> PyResult<String> {
    if count <= 0 || value.is_empty() {
        return Ok(String::new());
    }
    let count = usize::try_from(count).map_err(|_| PyError::overflow())?;
    let capacity = value
        .len()
        .checked_mul(count)
        .ok_or_else(PyError::overflow)?;
    let mut result = String::new();
    result
        .try_reserve(capacity)
        .map_err(|error| PyError::runtime(format!("cannot allocate repeated string: {error}")))?;
    for _ in 0..count {
        result.push_str(value);
    }
    Ok(result)
}

pub fn str_repr(value: &str) -> String {
    let quote = if value.contains('\'') && !value.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut result = String::new();
    result.push(quote);
    for character in value.chars() {
        match character {
            '\\' => result.push_str("\\\\"),
            '\n' => result.push_str("\\n"),
            '\r' => result.push_str("\\r"),
            '\t' => result.push_str("\\t"),
            character if character == quote => {
                result.push('\\');
                result.push(character);
            }
            character if character.is_control() => {
                let code = character as u32;
                if code <= 255 {
                    result.push_str(&format!("\\x{code:02x}"));
                } else {
                    result.push_str(&format!("\\u{code:04x}"));
                }
            }
            character => result.push(character),
        }
    }
    result.push(quote);
    result
}
