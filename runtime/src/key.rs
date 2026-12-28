use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use crate::{EmptyTuple, ErrorKind, PyEq, PyError, PyResult, Union2, numeric_compare};

/// A key with pure, non-reentrant native equality and hash operations.
pub trait PyKey: Clone {
    /// Opt in only when hash_into uses the canonical stream for every value.
    /// The default keeps existing extension keys, including their union use,
    /// on the legacy prehashed path.
    const CANONICAL_HASH: bool = false;

    fn key_eq(&self, other: &Self) -> bool;
    fn key_hash(&self) -> u64;

    /// Feed a canonical key representation into the table's keyed hasher.
    /// Existing SDK implementations retain their historical prehashed behavior;
    /// implementations may override this to avoid hashing their key twice.
    /// Equal keys, including numeric union alternatives, must write the same
    /// representation. `key_hash` remains the compatibility API.
    fn hash_into<H: Hasher>(&self, state: &mut H) {
        state.write_u64(self.key_hash());
    }

    fn validate_key(&self) -> PyResult<()> {
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Key<T>(pub T);

impl<T: PyKey> PartialEq for Key<T> {
    fn eq(&self, other: &Self) -> bool {
        self.0.key_eq(&other.0)
    }
}

impl<T: PyKey> Eq for Key<T> {}

impl<T: PyKey> Hash for Key<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash_into(state);
    }
}

#[inline]
fn write_integer<H: Hasher>(value: i64, state: &mut H) {
    state.write_u8(0);
    state.write_i64(value);
}

#[inline]
fn write_float<H: Hasher>(value: f64, state: &mut H) {
    if value.is_finite()
        && value.fract() == 0.0
        && value >= i64::MIN as f64
        && value < 9223372036854775808.0
    {
        write_integer(value as i64, state);
    } else {
        state.write_u8(1);
        state.write_u64(value.to_bits());
    }
}

fn integer_hash(value: i64) -> u64 {
    let mut state = DefaultHasher::new();
    state.write_u8(0);
    state.write_i64(value);
    state.finish()
}

impl PyKey for i64 {
    const CANONICAL_HASH: bool = true;
    fn key_eq(&self, other: &Self) -> bool {
        self == other
    }

    fn key_hash(&self) -> u64 {
        integer_hash(*self)
    }

    #[inline]
    fn hash_into<H: Hasher>(&self, state: &mut H) {
        write_integer(*self, state);
    }
}

impl PyKey for bool {
    const CANONICAL_HASH: bool = true;
    fn key_eq(&self, other: &Self) -> bool {
        self == other
    }

    fn key_hash(&self) -> u64 {
        integer_hash(i64::from(*self))
    }

    #[inline]
    fn hash_into<H: Hasher>(&self, state: &mut H) {
        write_integer(i64::from(*self), state);
    }
}

impl PyKey for f64 {
    const CANONICAL_HASH: bool = true;
    fn key_eq(&self, other: &Self) -> bool {
        self == other
            || matches!((crate::nan_identity(*self), crate::nan_identity(*other)), (Some(left), Some(right)) if left == right)
    }

    fn key_hash(&self) -> u64 {
        if self.is_finite()
            && self.fract() == 0.0
            && *self >= i64::MIN as f64
            && *self < 9223372036854775808.0
        {
            return integer_hash(*self as i64);
        }
        let mut state = DefaultHasher::new();
        state.write_u8(1);
        state.write_u64(self.to_bits());
        state.finish()
    }

    #[inline]
    fn hash_into<H: Hasher>(&self, state: &mut H) {
        write_float(*self, state);
    }

    fn validate_key(&self) -> PyResult<()> {
        if self.is_nan() && crate::nan_identity(*self).is_none() {
            return Err(PyError::new(
                ErrorKind::ValueError,
                "a native SDK NaN must be created with fresh_float before use as a key",
            ));
        }
        Ok(())
    }
}

impl PyKey for String {
    const CANONICAL_HASH: bool = true;
    fn key_eq(&self, other: &Self) -> bool {
        self == other
    }

    fn key_hash(&self) -> u64 {
        let mut state = DefaultHasher::new();
        state.write_u8(2);
        self.hash(&mut state);
        state.finish()
    }

    #[inline]
    fn hash_into<H: Hasher>(&self, state: &mut H) {
        state.write_u8(2);
        self.hash(state);
    }
}

impl PyKey for () {
    const CANONICAL_HASH: bool = true;
    fn key_eq(&self, _other: &Self) -> bool {
        true
    }

    fn key_hash(&self) -> u64 {
        let mut state = DefaultHasher::new();
        state.write_u8(3);
        state.finish()
    }

    #[inline]
    fn hash_into<H: Hasher>(&self, state: &mut H) {
        state.write_u8(3);
    }
}

impl PyKey for EmptyTuple {
    const CANONICAL_HASH: bool = true;
    fn key_eq(&self, _other: &Self) -> bool {
        true
    }

    fn key_hash(&self) -> u64 {
        let mut state = DefaultHasher::new();
        state.write_u8(4);
        state.finish()
    }

    #[inline]
    fn hash_into<H: Hasher>(&self, state: &mut H) {
        state.write_u8(4);
        state.write_usize(0);
    }
}

impl<A: PyKey + PyEq, B: PyKey + PyEq> PyKey for Union2<A, B> {
    const CANONICAL_HASH: bool = A::CANONICAL_HASH && B::CANONICAL_HASH;
    fn key_eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::A(left), Self::A(right)) => left.key_eq(right),
            (Self::B(left), Self::B(right)) => left.key_eq(right),
            _ => match (self.numeric_value(), other.numeric_value()) {
                (Some(left), Some(right)) => {
                    numeric_compare(left, right) == Some(std::cmp::Ordering::Equal)
                }
                _ => false,
            },
        }
    }

    fn key_hash(&self) -> u64 {
        match self {
            Self::A(value) => value.key_hash(),
            Self::B(value) => value.key_hash(),
        }
    }

    #[inline]
    fn hash_into<H: Hasher>(&self, state: &mut H) {
        // Both sides must use the same protocol. An existing extension key
        // may define equality/hash independently of PyEq::numeric_value when
        // the other alternative is nonnumeric. Fallback for the entire union
        // preserves that contract and legacy cross-numeric key_hash equality.
        if Self::CANONICAL_HASH {
            match self {
                Self::A(value) => value.hash_into(state),
                Self::B(value) => value.hash_into(state),
            }
        } else {
            state.write_u64(self.key_hash());
        }
    }

    fn validate_key(&self) -> PyResult<()> {
        match self {
            Self::A(value) => value.validate_key(),
            Self::B(value) => value.validate_key(),
        }
    }
}

macro_rules! tuple_keys {
    ($($name:ident:$index:tt),+) => {
        impl<$($name: PyKey),+> PyKey for ($($name,)+) {
            const CANONICAL_HASH: bool = true;
            fn key_eq(&self, other: &Self) -> bool {
                $(if !self.$index.key_eq(&other.$index) { return false; })+
                true
            }

            fn key_hash(&self) -> u64 {
                let mut state = DefaultHasher::new();
                state.write_u8(4);
                $(state.write_u64(self.$index.key_hash());)+
                state.finish()
            }

            #[inline]
            fn hash_into<KeyHasher: Hasher>(&self, state: &mut KeyHasher) {
                state.write_u8(4);
                state.write_usize([$(stringify!($name)),+].len());
                $(self.$index.hash_into(state);)+
            }

            fn validate_key(&self) -> PyResult<()> {
                $(self.$index.validate_key()?;)+
                Ok(())
            }
        }
    };
}

tuple_keys!(A:0);
tuple_keys!(A:0, B:1);
tuple_keys!(A:0, B:1, C:2);
tuple_keys!(A:0, B:1, C:2, D:3);
tuple_keys!(A:0, B:1, C:2, D:3, E:4);
tuple_keys!(A:0, B:1, C:2, D:3, E:4, F:5);
tuple_keys!(A:0, B:1, C:2, D:3, E:4, F:5, G:6);
tuple_keys!(A:0, B:1, C:2, D:3, E:4, F:5, G:6, H:7);
tuple_keys!(A:0, B:1, C:2, D:3, E:4, F:5, G:6, H:7, I:8);
tuple_keys!(A:0, B:1, C:2, D:3, E:4, F:5, G:6, H:7, I:8, J:9);
tuple_keys!(A:0, B:1, C:2, D:3, E:4, F:5, G:6, H:7, I:8, J:9, K:10);
tuple_keys!(A:0, B:1, C:2, D:3, E:4, F:5, G:6, H:7, I:8, J:9, K:10, L:11);
