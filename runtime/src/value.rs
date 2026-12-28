use std::cmp::Ordering;

use crate::{Dict, List, PyError, PyKey, PyRange, PyResult, Set, str_repr};

pub trait PyDisplay {
    fn py_repr(&self) -> PyResult<String>;

    fn is_none(&self) -> bool {
        false
    }

    fn py_str(&self) -> PyResult<String> {
        self.py_repr()
    }
}

pub trait PyTruth {
    fn truthy(&self) -> PyResult<bool>;
}

pub trait PyEq {
    fn py_eq(&self, other: &Self) -> PyResult<bool>;

    fn numeric_value(&self) -> Option<NumericValue> {
        None
    }

    fn object_value(&self) -> Option<crate::ObjectValue> {
        None
    }

    fn equality_identity(&self) -> Option<usize> {
        None
    }
}

pub trait PyCompare: PyEq {
    fn py_cmp(&self, other: &Self) -> PyResult<Option<Ordering>>;
}

pub trait PyIdentity {
    fn py_is(&self, other: &Self) -> PyResult<bool>;

    fn object_identity(&self) -> Option<usize> {
        None
    }
}

pub fn identity_cross<L: PyIdentity, R: PyIdentity>(left: &L, right: &R) -> PyResult<bool> {
    Ok(match (left.object_identity(), right.object_identity()) {
        (Some(left), Some(right)) => left == right,
        _ => false,
    })
}

pub fn identity_unavailable() -> PyResult<bool> {
    Err(PyError::new(
        crate::ErrorKind::TypeError,
        "identity for numeric and string values requires an explicit object representation",
    ))
}

#[inline]
pub fn discard<T>(_value: T) {}

#[derive(Clone, Copy, Debug)]
pub enum NumericValue {
    Int(i64),
    Float(f64),
}

pub fn numeric_compare(left: NumericValue, right: NumericValue) -> Option<Ordering> {
    match (left, right) {
        (NumericValue::Int(left), NumericValue::Int(right)) => Some(left.cmp(&right)),
        (NumericValue::Float(left), NumericValue::Float(right)) => left.partial_cmp(&right),
        (NumericValue::Int(left), NumericValue::Float(right)) => int_float_compare(left, right),
        (NumericValue::Float(left), NumericValue::Int(right)) => {
            int_float_compare(right, left).map(Ordering::reverse)
        }
    }
}

fn int_float_compare(integer: i64, float: f64) -> Option<Ordering> {
    if float.is_nan() {
        return None;
    }
    if float >= 9223372036854775808.0 {
        return Some(Ordering::Less);
    }
    if float < i64::MIN as f64 {
        return Some(Ordering::Greater);
    }
    let truncated = float as i64;
    match integer.cmp(&truncated) {
        Ordering::Equal => (integer as f64).partial_cmp(&float),
        ordering => Some(ordering),
    }
}

macro_rules! primitive_value {
    ($kind:ty, $numeric:expr) => {
        impl PyEq for $kind {
            fn py_eq(&self, other: &Self) -> PyResult<bool> {
                Ok(self == other)
            }

            fn numeric_value(&self) -> Option<NumericValue> {
                $numeric(self)
            }
        }

        impl PyCompare for $kind {
            fn py_cmp(&self, other: &Self) -> PyResult<Option<Ordering>> {
                Ok(self.partial_cmp(other))
            }
        }
    };
}

primitive_value!(i64, |value: &i64| Some(NumericValue::Int(*value)));
impl PyEq for f64 {
    fn py_eq(&self, other: &Self) -> PyResult<bool> {
        Ok(self == other)
    }
    fn numeric_value(&self) -> Option<NumericValue> {
        Some(NumericValue::Float(*self))
    }
    fn equality_identity(&self) -> Option<usize> {
        crate::nan_identity(*self)
    }
}
impl PyCompare for f64 {
    fn py_cmp(&self, other: &Self) -> PyResult<Option<Ordering>> {
        Ok(self.partial_cmp(other))
    }
}

pub fn container_equal<T: PyEq>(left: &T, right: &T) -> PyResult<bool> {
    if matches!((left.equality_identity(), right.equality_identity()), (Some(left), Some(right)) if left == right)
    {
        return Ok(true);
    }
    left.py_eq(right)
}
primitive_value!(bool, |value: &bool| Some(NumericValue::Int(i64::from(
    *value
))));
primitive_value!(String, |_value: &String| None);
impl PyEq for () {
    fn py_eq(&self, _: &Self) -> PyResult<bool> {
        Ok(true)
    }
}
impl PyCompare for () {
    fn py_cmp(&self, _: &Self) -> PyResult<Option<Ordering>> {
        Err(PyError::new(
            crate::ErrorKind::TypeError,
            "ordering is not defined for None",
        ))
    }
}

impl PyIdentity for () {
    fn py_is(&self, _other: &Self) -> PyResult<bool> {
        Ok(true)
    }
}

impl PyIdentity for bool {
    fn py_is(&self, other: &Self) -> PyResult<bool> {
        Ok(self == other)
    }
}

impl<T> PyIdentity for List<T> {
    fn py_is(&self, other: &Self) -> PyResult<bool> {
        Ok(self.is(other))
    }
}

impl<K: PyKey, V> PyIdentity for Dict<K, V> {
    fn py_is(&self, other: &Self) -> PyResult<bool> {
        Ok(self.is(other))
    }
}

impl<T: PyKey> PyIdentity for Set<T> {
    fn py_is(&self, other: &Self) -> PyResult<bool> {
        Ok(self.is(other))
    }
}

impl PyDisplay for i64 {
    fn py_repr(&self) -> PyResult<String> {
        Ok(self.to_string())
    }
}

impl PyTruth for i64 {
    fn truthy(&self) -> PyResult<bool> {
        Ok(*self != 0)
    }
}

impl PyDisplay for f64 {
    fn py_repr(&self) -> PyResult<String> {
        if self.is_nan() {
            return Ok("nan".to_owned());
        }
        if *self == f64::INFINITY {
            return Ok("inf".to_owned());
        }
        if *self == f64::NEG_INFINITY {
            return Ok("-inf".to_owned());
        }
        // Debug keeps the .0 suffix of integral floating-point values.
        let formatted = format!("{self:?}");
        if let Some((mantissa, exponent)) = formatted.split_once('e') {
            let exponent: i32 = exponent.parse().expect("Rust emits a valid exponent");
            return Ok(format!("{mantissa}e{exponent:+03}"));
        }
        Ok(formatted)
    }
}

impl PyTruth for f64 {
    fn truthy(&self) -> PyResult<bool> {
        Ok(*self != 0.0)
    }
}

impl PyDisplay for bool {
    fn py_repr(&self) -> PyResult<String> {
        Ok(if *self { "True" } else { "False" }.to_owned())
    }
}

impl PyTruth for bool {
    fn truthy(&self) -> PyResult<bool> {
        Ok(*self)
    }
}

impl PyDisplay for () {
    fn is_none(&self) -> bool {
        true
    }
    fn py_repr(&self) -> PyResult<String> {
        Ok("None".to_owned())
    }
}

impl PyTruth for () {
    fn truthy(&self) -> PyResult<bool> {
        Ok(false)
    }
}

impl PyDisplay for String {
    fn py_repr(&self) -> PyResult<String> {
        Ok(str_repr(self))
    }

    fn py_str(&self) -> PyResult<String> {
        Ok(self.clone())
    }
}

impl PyTruth for String {
    fn truthy(&self) -> PyResult<bool> {
        Ok(!self.is_empty())
    }
}

impl PyDisplay for str {
    fn py_repr(&self) -> PyResult<String> {
        Ok(str_repr(self))
    }

    fn py_str(&self) -> PyResult<String> {
        Ok(self.to_owned())
    }
}

impl<T: PyDisplay> PyDisplay for Option<T> {
    fn is_none(&self) -> bool {
        self.as_ref().is_none_or(PyDisplay::is_none)
    }
    fn py_repr(&self) -> PyResult<String> {
        match self {
            Some(value) => value.py_repr(),
            None => ().py_repr(),
        }
    }

    fn py_str(&self) -> PyResult<String> {
        match self {
            Some(value) => value.py_str(),
            None => ().py_str(),
        }
    }
}

impl<T: PyTruth> PyTruth for Option<T> {
    fn truthy(&self) -> PyResult<bool> {
        match self {
            Some(value) => value.truthy(),
            None => Ok(false),
        }
    }
}

impl<T: PyEq> PyEq for Option<T> {
    fn py_eq(&self, other: &Self) -> PyResult<bool> {
        match (self, other) {
            (Some(left), Some(right)) => left.py_eq(right),
            (None, None) => Ok(true),
            _ => Ok(false),
        }
    }
}

impl<T: PyDisplay + Clone> PyDisplay for List<T> {
    fn py_repr(&self) -> PyResult<String> {
        let mut parts = Vec::new();
        for value in self.snapshot()? {
            parts.push(value.py_repr()?);
        }
        Ok(format!("[{}]", parts.join(", ")))
    }
}

impl<T> PyTruth for List<T> {
    fn truthy(&self) -> PyResult<bool> {
        Ok(!self.is_empty()?)
    }
}

impl<T: PyEq + Clone> PyEq for List<T> {
    fn py_eq(&self, other: &Self) -> PyResult<bool> {
        if self.is(other) {
            return Ok(true);
        }
        let left = self.snapshot()?;
        let right = other.snapshot()?;
        if left.len() != right.len() {
            return Ok(false);
        }
        for (left, right) in left.iter().zip(&right) {
            if !container_equal(left, right)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

impl<T: PyCompare + Clone> PyCompare for List<T> {
    fn py_cmp(&self, other: &Self) -> PyResult<Option<Ordering>> {
        let left = self.snapshot()?;
        let right = other.snapshot()?;
        for (left, right) in left.iter().zip(&right) {
            if !container_equal(left, right)? {
                return left.py_cmp(right);
            }
        }
        Ok(Some(left.len().cmp(&right.len())))
    }
}

impl<K: PyDisplay + PyKey, V: PyDisplay + Clone> PyDisplay for Dict<K, V> {
    fn py_repr(&self) -> PyResult<String> {
        let mut parts = Vec::new();
        for (key, value) in self.snapshot()? {
            parts.push(format!("{}: {}", key.py_repr()?, value.py_repr()?));
        }
        Ok(format!("{{{}}}", parts.join(", ")))
    }
}

impl<K: PyKey, V> PyTruth for Dict<K, V> {
    fn truthy(&self) -> PyResult<bool> {
        Ok(!self.is_empty()?)
    }
}

impl<K: PyKey, V: PyEq + Clone> PyEq for Dict<K, V> {
    fn py_eq(&self, other: &Self) -> PyResult<bool> {
        if self.is(other) {
            return Ok(true);
        }
        if self.len()? != other.len()? {
            return Ok(false);
        }
        for (key, value) in self.snapshot()? {
            if !other.contains(&key)? || !container_equal(&value, &other.get(&key)?)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

impl<T: PyDisplay + PyKey> PyDisplay for Set<T> {
    fn py_repr(&self) -> PyResult<String> {
        let values = self.snapshot()?;
        if values.is_empty() {
            return Ok("set()".to_owned());
        }
        let parts: PyResult<Vec<String>> = values.iter().map(PyDisplay::py_repr).collect();
        Ok(format!("{{{}}}", parts?.join(", ")))
    }
}

impl<T: PyKey> PyTruth for Set<T> {
    fn truthy(&self) -> PyResult<bool> {
        Ok(!self.is_empty()?)
    }
}

impl<T: PyKey> PyEq for Set<T> {
    fn py_eq(&self, other: &Self) -> PyResult<bool> {
        if self.is(other) {
            return Ok(true);
        }
        if self.len()? != other.len()? {
            return Ok(false);
        }
        for value in self.snapshot()? {
            if !other.contains(&value)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

impl PyDisplay for PyRange {
    fn py_repr(&self) -> PyResult<String> {
        if self.step == 1 {
            Ok(format!("range({}, {})", self.start, self.stop))
        } else {
            Ok(format!(
                "range({}, {}, {})",
                self.start, self.stop, self.step
            ))
        }
    }
}

impl PyTruth for PyRange {
    fn truthy(&self) -> PyResult<bool> {
        Ok(!self.is_empty())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EmptyTuple;

impl PyDisplay for EmptyTuple {
    fn py_repr(&self) -> PyResult<String> {
        Ok("()".to_owned())
    }
}

impl PyTruth for EmptyTuple {
    fn truthy(&self) -> PyResult<bool> {
        Ok(false)
    }
}

impl PyEq for EmptyTuple {
    fn py_eq(&self, _other: &Self) -> PyResult<bool> {
        Ok(true)
    }
}
impl PyCompare for EmptyTuple {
    fn py_cmp(&self, _: &Self) -> PyResult<Option<Ordering>> {
        Ok(Some(Ordering::Equal))
    }
}

macro_rules! tuple_values {
    ($($name:ident:$index:tt),+) => {
        impl<$($name: PyDisplay),+> PyDisplay for ($($name,)+) {
            fn py_repr(&self) -> PyResult<String> {
                let parts = vec![$(self.$index.py_repr()?),+];
                let suffix = if parts.len() == 1 { "," } else { "" };
                Ok(format!("({}{suffix})", parts.join(", ")))
            }
        }

        impl<$($name),+> PyTruth for ($($name,)+) {
            fn truthy(&self) -> PyResult<bool> { Ok(true) }
        }

        impl<$($name: PyEq),+> PyEq for ($($name,)+) {
            fn py_eq(&self, other: &Self) -> PyResult<bool> {
                $(if !container_equal(&self.$index, &other.$index)? { return Ok(false); })+
                Ok(true)
            }
        }
        impl<$($name: PyCompare),+> PyCompare for ($($name,)+) {
            fn py_cmp(&self,other:&Self)->PyResult<Option<Ordering>> {
                $(if !container_equal(&self.$index,&other.$index)? {return self.$index.py_cmp(&other.$index);})+
                Ok(Some(Ordering::Equal))
            }
        }
    };
}

tuple_values!(A:0);
tuple_values!(A:0, B:1);
tuple_values!(A:0, B:1, C:2);
tuple_values!(A:0, B:1, C:2, D:3);
tuple_values!(A:0, B:1, C:2, D:3, E:4);
tuple_values!(A:0, B:1, C:2, D:3, E:4, F:5);
tuple_values!(A:0, B:1, C:2, D:3, E:4, F:5, G:6);
tuple_values!(A:0, B:1, C:2, D:3, E:4, F:5, G:6, H:7);
tuple_values!(A:0, B:1, C:2, D:3, E:4, F:5, G:6, H:7, I:8);
tuple_values!(A:0, B:1, C:2, D:3, E:4, F:5, G:6, H:7, I:8, J:9);
tuple_values!(A:0, B:1, C:2, D:3, E:4, F:5, G:6, H:7, I:8, J:9, K:10);
tuple_values!(A:0, B:1, C:2, D:3, E:4, F:5, G:6, H:7, I:8, J:9, K:10, L:11);

pub fn equal<T: PyEq>(left: &T, right: &T) -> PyResult<bool> {
    left.py_eq(right)
}

pub fn less<T: PyCompare>(left: &T, right: &T) -> PyResult<bool> {
    Ok(left.py_cmp(right)? == Some(Ordering::Less))
}

pub fn less_equal<T: PyCompare>(left: &T, right: &T) -> PyResult<bool> {
    Ok(matches!(
        left.py_cmp(right)?,
        Some(Ordering::Less | Ordering::Equal)
    ))
}

pub fn greater<T: PyCompare>(left: &T, right: &T) -> PyResult<bool> {
    less(right, left)
}

pub fn greater_equal<T: PyCompare>(left: &T, right: &T) -> PyResult<bool> {
    less_equal(right, left)
}

pub fn repr<T: PyDisplay + ?Sized>(value: &T) -> PyResult<String> {
    value.py_repr()
}

pub fn str_value<T: PyDisplay + ?Sized>(value: &T) -> PyResult<String> {
    value.py_str()
}

pub fn truthy<T: PyTruth + ?Sized>(value: &T) -> PyResult<bool> {
    value.truthy()
}

impl PyDisplay for PyError {
    fn py_repr(&self) -> PyResult<String> {
        self.exception_repr()
    }

    fn py_str(&self) -> PyResult<String> {
        self.message()
    }
}

impl PyTruth for PyError {
    fn truthy(&self) -> PyResult<bool> {
        Ok(true)
    }
}

impl PyEq for PyError {
    fn py_eq(&self, other: &Self) -> PyResult<bool> {
        Ok(self == other)
    }
    fn equality_identity(&self) -> Option<usize> {
        Some(self.identity())
    }
}

impl PyIdentity for PyError {
    fn py_is(&self, other: &Self) -> PyResult<bool> {
        Ok(self == other)
    }
    fn object_identity(&self) -> Option<usize> {
        Some(self.identity())
    }
}
