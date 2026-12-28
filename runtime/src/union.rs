use std::cmp::Ordering;

use crate::{
    ErrorKind, NumericValue, PyCompare, PyDisplay, PyEq, PyError, PyIdentity, PyResult, PyTruth,
    int_pow, numeric_compare, pow_float,
};

#[derive(Clone, Debug)]
pub enum Union2<A, B> {
    A(A),
    B(B),
}

impl<A, B> Union2<A, B> {
    pub fn is_a(&self) -> bool {
        matches!(self, Self::A(_))
    }

    pub fn is_b(&self) -> bool {
        matches!(self, Self::B(_))
    }
}

impl<A: Clone, B> Union2<A, B> {
    pub fn as_a(&self) -> PyResult<A> {
        match self {
            Self::A(value) => Ok(value.clone()),
            Self::B(_) => Err(PyError::new(
                ErrorKind::TypeError,
                "union value does not have the requested first type",
            )),
        }
    }
}

impl<A, B: Clone> Union2<A, B> {
    pub fn as_b(&self) -> PyResult<B> {
        match self {
            Self::B(value) => Ok(value.clone()),
            Self::A(_) => Err(PyError::new(
                ErrorKind::TypeError,
                "union value does not have the requested second type",
            )),
        }
    }
}

impl<A: PyDisplay, B: PyDisplay> PyDisplay for Union2<A, B> {
    fn is_none(&self) -> bool {
        match self {
            Self::A(value) => value.is_none(),
            Self::B(value) => value.is_none(),
        }
    }
    fn py_repr(&self) -> PyResult<String> {
        match self {
            Self::A(value) => value.py_repr(),
            Self::B(value) => value.py_repr(),
        }
    }

    fn py_str(&self) -> PyResult<String> {
        match self {
            Self::A(value) => value.py_str(),
            Self::B(value) => value.py_str(),
        }
    }
}

impl<A: PyTruth, B: PyTruth> PyTruth for Union2<A, B> {
    fn truthy(&self) -> PyResult<bool> {
        match self {
            Self::A(value) => value.truthy(),
            Self::B(value) => value.truthy(),
        }
    }
}

impl<A: PyEq, B: PyEq> PyEq for Union2<A, B> {
    fn py_eq(&self, other: &Self) -> PyResult<bool> {
        match (self, other) {
            (Self::A(left), Self::A(right)) => left.py_eq(right),
            (Self::B(left), Self::B(right)) => left.py_eq(right),
            _ => match (self.numeric_value(), other.numeric_value()) {
                (Some(left), Some(right)) => {
                    Ok(numeric_compare(left, right) == Some(Ordering::Equal))
                }
                _ => match (self.object_value(), other.object_value()) {
                    (Some(left), Some(right)) => left.equal(&right),
                    _ => Ok(
                        matches!((self.equality_identity(), other.equality_identity()),
                        (Some(left), Some(right)) if left == right),
                    ),
                },
            },
        }
    }

    fn numeric_value(&self) -> Option<NumericValue> {
        match self {
            Self::A(value) => value.numeric_value(),
            Self::B(value) => value.numeric_value(),
        }
    }

    fn object_value(&self) -> Option<crate::ObjectValue> {
        match self {
            Self::A(value) => value.object_value(),
            Self::B(value) => value.object_value(),
        }
    }

    fn equality_identity(&self) -> Option<usize> {
        match self {
            Self::A(value) => value.equality_identity(),
            Self::B(value) => value.equality_identity(),
        }
    }
}

impl<A: PyCompare, B: PyCompare> PyCompare for Union2<A, B> {
    fn py_cmp(&self, other: &Self) -> PyResult<Option<Ordering>> {
        match (self, other) {
            (Self::A(left), Self::A(right)) => left.py_cmp(right),
            (Self::B(left), Self::B(right)) => left.py_cmp(right),
            _ => match (self.numeric_value(), other.numeric_value()) {
                (Some(left), Some(right)) => Ok(numeric_compare(left, right)),
                _ => Err(PyError::new(
                    ErrorKind::TypeError,
                    "ordering is not defined between these union alternatives",
                )),
            },
        }
    }
}

impl<A: PyIdentity, B: PyIdentity> PyIdentity for Union2<A, B> {
    fn py_is(&self, other: &Self) -> PyResult<bool> {
        match (self, other) {
            (Self::A(left), Self::A(right)) => left.py_is(right),
            (Self::B(left), Self::B(right)) => left.py_is(right),
            _ => Ok(matches!((self.object_identity(), other.object_identity()),
                (Some(left), Some(right)) if left == right)),
        }
    }

    fn object_identity(&self) -> Option<usize> {
        match self {
            Self::A(value) => value.object_identity(),
            Self::B(value) => value.object_identity(),
        }
    }
}

pub fn int_pow_union(base: i64, exponent: i64) -> PyResult<Union2<i64, f64>> {
    if exponent < 0 {
        let magnitude = pow_float((base as f64).abs(), exponent as f64)?;
        let result = if base < 0 && exponent & 1 != 0 {
            -magnitude
        } else {
            magnitude
        };
        return Ok(Union2::B(result));
    }
    int_pow(base, exponent).map(Union2::A)
}
