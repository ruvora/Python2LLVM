use std::cmp::Ordering;
use std::io::Write;

use crate::{
    Dict, DictIter, ErrorKind, List, ListIter, PyCompare, PyError, PyKey, PyRange, PyResult,
    RangeIter, Set, SetIter, int_add,
};

pub fn repr_value<T: crate::PyDisplay + ?Sized>(value: &T) -> PyResult<String> {
    value.py_repr()
}
pub fn missing_exception_field<T>(field: &str) -> PyResult<T> {
    Err(PyError::new(
        ErrorKind::AttributeError,
        format!("exception has no initialized attribute '{field}'"),
    ))
}
pub fn read_exception_field<T: Clone>(slot: &crate::Global<T>, field: &str) -> PyResult<T> {
    slot.lookup()?.ok_or_else(|| {
        PyError::new(
            ErrorKind::AttributeError,
            format!("exception has no initialized attribute '{field}'"),
        )
    })
}
pub fn optional_union<T>(value: Option<T>) -> crate::Union2<(), T> {
    match value {
        None => crate::Union2::A(()),
        Some(value) => crate::Union2::B(value),
    }
}
pub fn optional_from_union<T>(value: crate::Union2<(), T>) -> Option<T> {
    match value {
        crate::Union2::A(()) => None,
        crate::Union2::B(value) => Some(value),
    }
}
pub fn exception_traceback(error: &PyError) -> Option<crate::Traceback> {
    if error.traceback().is_empty() {
        None
    } else {
        Some(crate::Traceback::from_error(error))
    }
}

pub trait PyIterable {
    type Item;
    type Iter: Iterator<Item = PyResult<Self::Item>>;

    fn py_iter(&self) -> PyResult<Self::Iter>;
}
pub fn iterable_contains<I: PyIterable + ?Sized>(iterable: &I, needle: &I::Item) -> PyResult<bool>
where
    I::Item: crate::PyEq,
{
    for value in iterable.py_iter()? {
        if crate::container_equal(&value?, needle)? {
            return Ok(true);
        }
    }
    Ok(false)
}

impl<T: Clone> PyIterable for List<T> {
    type Item = T;
    type Iter = ListIter<T>;

    fn py_iter(&self) -> PyResult<Self::Iter> {
        Ok(self.iter())
    }
}

impl<K: PyKey, V: Clone> PyIterable for Dict<K, V> {
    type Item = K;
    type Iter = DictIter<K, V>;

    fn py_iter(&self) -> PyResult<Self::Iter> {
        self.iter()
    }
}

impl<T: PyKey> PyIterable for Set<T> {
    type Item = T;
    type Iter = SetIter<T>;

    fn py_iter(&self) -> PyResult<Self::Iter> {
        self.iter()
    }
}

impl PyIterable for PyRange {
    type Item = i64;
    type Iter = RangeIter;

    #[inline(always)]
    fn py_iter(&self) -> PyResult<Self::Iter> {
        Ok(self.iter())
    }
}

impl PyIterable for str {
    type Item = String;
    type Iter = std::vec::IntoIter<PyResult<String>>;

    fn py_iter(&self) -> PyResult<Self::Iter> {
        Ok(self
            .chars()
            .map(|character| Ok(character.to_string()))
            .collect::<Vec<_>>()
            .into_iter())
    }
}

impl PyIterable for String {
    type Item = String;
    type Iter = std::vec::IntoIter<PyResult<String>>;

    fn py_iter(&self) -> PyResult<Self::Iter> {
        self.as_str().py_iter()
    }
}

pub fn collect_iterable<I: PyIterable + ?Sized>(iterable: &I) -> PyResult<List<I::Item>> {
    let values = iterable.py_iter()?.collect::<PyResult<Vec<_>>>()?;
    Ok(List::from_vec(values))
}

pub fn set_from_iterable<I: PyIterable + ?Sized>(iterable: &I) -> PyResult<Set<I::Item>>
where
    I::Item: PyKey,
{
    let values = iterable.py_iter()?.collect::<PyResult<Vec<_>>>()?;
    Set::from_vec(values)
}

pub fn extend_iterable<I: PyIterable + ?Sized>(target: &List<I::Item>, source: &I) -> PyResult<()>
where
    I::Item: Clone,
{
    target.extend(&collect_iterable(source)?)
}

pub fn iterable_min<I: PyIterable + ?Sized>(iterable: &I) -> PyResult<I::Item>
where
    I::Item: PyCompare,
{
    extreme(iterable.py_iter()?, false)
}

pub fn iterable_max<I: PyIterable + ?Sized>(iterable: &I) -> PyResult<I::Item>
where
    I::Item: PyCompare,
{
    extreme(iterable.py_iter()?, true)
}

pub fn min_values<T: PyCompare + Clone>(values: &[T]) -> PyResult<T> {
    extreme(values.iter().cloned().map(Ok), false)
}

pub fn max_values<T: PyCompare + Clone>(values: &[T]) -> PyResult<T> {
    extreme(values.iter().cloned().map(Ok), true)
}

fn extreme<T: PyCompare>(
    mut values: impl Iterator<Item = PyResult<T>>,
    maximum: bool,
) -> PyResult<T> {
    let mut selected = values.next().ok_or_else(|| {
        PyError::new(ErrorKind::ValueError, "min/max received an empty iterable")
    })??;
    let wanted = if maximum {
        Ordering::Greater
    } else {
        Ordering::Less
    };
    for value in values {
        let value = value?;
        if value.py_cmp(&selected)? == Some(wanted) {
            selected = value;
        }
    }
    Ok(selected)
}

pub trait NativeSum: Sized {
    type Output;

    fn sum(values: impl Iterator<Item = PyResult<Self>>) -> PyResult<Self::Output>;
}

impl NativeSum for i64 {
    type Output = i64;

    fn sum(mut values: impl Iterator<Item = PyResult<Self>>) -> PyResult<Self::Output> {
        values.try_fold(0_i64, |total, value| int_add(total, value?))
    }
}

impl NativeSum for bool {
    type Output = i64;

    fn sum(mut values: impl Iterator<Item = PyResult<Self>>) -> PyResult<Self::Output> {
        values.try_fold(0_i64, |total, value| int_add(total, i64::from(value?)))
    }
}

impl NativeSum for f64 {
    type Output = f64;

    fn sum(values: impl Iterator<Item = PyResult<Self>>) -> PyResult<Self::Output> {
        let mut high = 0.0_f64;
        let mut low = 0.0_f64;
        for value in values {
            let value = value?;
            let combined = high + value;
            low += if high.abs() >= value.abs() {
                (high - combined) + value
            } else {
                (value - combined) + high
            };
            high = combined;
        }
        crate::fresh_float(if high.is_finite() { high + low } else { high })
    }
}

pub fn iterable_sum<I: PyIterable + ?Sized>(
    iterable: &I,
) -> PyResult<<I::Item as NativeSum>::Output>
where
    I::Item: NativeSum,
{
    <I::Item as NativeSum>::sum(iterable.py_iter()?)
}

fn python_whitespace(character: char) -> bool {
    character.is_whitespace() || matches!(character, '\u{1c}'..='\u{1f}')
}

pub fn str_strip(value: &str) -> String {
    value.trim_matches(python_whitespace).to_owned()
}

/// Lowercase a borrowed trimmed view without materializing the intermediate
/// strip result. The compiler selects this only for the builtin zero-arg chain.
#[inline]
pub fn str_strip_lower(value: &str) -> String {
    value.trim_matches(python_whitespace).to_lowercase()
}

pub fn str_split_whitespace(value: &str) -> List<String> {
    List::from_vec(
        value
            .split(python_whitespace)
            .filter(|part| !part.is_empty())
            .map(str::to_owned)
            .collect(),
    )
}

pub fn input(prompt: &str) -> PyResult<String> {
    let stdout = std::io::stdout();
    let mut stdout = stdout.lock();
    stdout.write_all(prompt.as_bytes())?;
    stdout.flush()?;
    drop(stdout);

    let mut line = String::new();
    if std::io::stdin().read_line(&mut line)? == 0 {
        return Err(PyError::new(ErrorKind::EOFError, "EOF when reading a line"));
    }
    if line.ends_with('\n') {
        line.pop();
        if line.ends_with('\r') {
            line.pop();
        }
    }
    Ok(line)
}
