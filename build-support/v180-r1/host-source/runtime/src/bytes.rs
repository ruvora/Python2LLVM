//! Immutable binary data. Clones share an allocation; no UTF-8 conversion is
//! performed unless the caller explicitly requests strict decoding.
use std::{cmp::Ordering, collections::hash_map::DefaultHasher, hash::Hasher, sync::Arc};

use crate::{
    ErrorKind, GraphId, PyCompare, PyDisplay, PyEq, PyError, PyGraph, PyIdentity, PyIterable,
    PyKey, PyResult, PyTransfer, PyTruth, normalize_index, slice_positions,
};

#[derive(Clone, Debug, Default)]
pub struct Bytes(Arc<[u8]>);

impl Bytes {
    pub fn from_slice(value: &[u8]) -> Self {
        Self(Arc::from(value))
    }

    pub fn from_vec(value: Vec<u8>) -> Self {
        Self(Arc::from(value))
    }

    /// A borrowed, binary-safe SDK view whose lifetime is tied to this handle.
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.0
    }

    pub fn len(&self) -> PyResult<i64> {
        i64::try_from(self.0.len()).map_err(|_| PyError::overflow())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn get(&self, index: i64) -> PyResult<i64> {
        let index = normalize_index(index, self.0.len())?;
        Ok(i64::from(self.0[index]))
    }

    pub fn slice(
        &self,
        start: Option<i64>,
        stop: Option<i64>,
        step: Option<i64>,
    ) -> PyResult<Self> {
        let positions = slice_positions(self.0.len(), start, stop, step)?;
        if step.unwrap_or(1) == 1
            && positions.len() == self.0.len()
            && positions.first().is_none_or(|index| *index == 0)
        {
            return Ok(self.clone());
        }
        Ok(Self::from_vec(
            positions.into_iter().map(|index| self.0[index]).collect(),
        ))
    }

    pub fn iter(&self) -> BytesIter {
        BytesIter {
            value: self.clone(),
            offset: 0,
        }
    }

    pub fn contains(&self, needle: &i64) -> PyResult<bool> {
        let needle = u8::try_from(*needle)
            .map_err(|_| PyError::new(ErrorKind::ValueError, "byte must be in range(0, 256)"))?;
        Ok(self.0.contains(&needle))
    }

    pub fn decode_utf8(&self) -> PyResult<String> {
        match std::str::from_utf8(&self.0) {
            Ok(value) => Ok(value.to_owned()),
            Err(error) => {
                let start = error.valid_up_to();
                let end = start + error.error_len().unwrap_or(self.0.len() - start);
                let reason = if error.error_len().is_none() {
                    "unexpected end of data"
                } else if matches!(self.0[start], 0x80..=0xc1 | 0xf5..=0xff) {
                    "invalid start byte"
                } else {
                    "invalid continuation byte"
                };
                Err(PyError::unicode_decode_error(
                    "utf-8",
                    self.clone(),
                    start as i64,
                    end as i64,
                    reason,
                ))
            }
        }
    }
}

pub fn str_encode_utf8(value: &str) -> Bytes {
    Bytes::from_slice(value.as_bytes())
}

pub fn bytes_decode_callable(value: Bytes) -> crate::Callable<(), String> {
    let receiver = value.object_identity().expect("bytes object identity");
    let thread_value = value.clone();
    crate::Callable::with_thread(
        move |()| value.decode_utf8(),
        move |()| thread_value.decode_utf8(),
    )
    .with_equality_key(receiver, "bytes.decode")
}

pub fn str_encode_callable(value: String) -> crate::Callable<(), Bytes> {
    let thread_value = value.clone();
    crate::Callable::with_thread(
        move |()| Ok(str_encode_utf8(&value)),
        move |()| Ok(str_encode_utf8(&thread_value)),
    )
}

pub struct BytesIter {
    value: Bytes,
    offset: usize,
}
impl Iterator for BytesIter {
    type Item = PyResult<i64>;
    fn next(&mut self) -> Option<Self::Item> {
        let value = *self.value.0.get(self.offset)?;
        self.offset += 1;
        Some(Ok(i64::from(value)))
    }
}
impl PyIterable for Bytes {
    type Item = i64;
    type Iter = BytesIter;
    fn py_iter(&self) -> PyResult<Self::Iter> {
        Ok(self.iter())
    }
}
impl PyDisplay for Bytes {
    fn py_repr(&self) -> PyResult<String> {
        let quote = if self.0.contains(&b'\'') && !self.0.contains(&b'"') {
            b'"'
        } else {
            b'\''
        };
        let mut result = String::from("b");
        result.push(char::from(quote));
        for &value in self.0.iter() {
            match value {
                b'\\' => result.push_str("\\\\"),
                b'\n' => result.push_str("\\n"),
                b'\r' => result.push_str("\\r"),
                b'\t' => result.push_str("\\t"),
                value if value == quote => {
                    result.push('\\');
                    result.push(char::from(value));
                }
                0x20..=0x7e => result.push(char::from(value)),
                value => result.push_str(&format!("\\x{value:02x}")),
            }
        }
        result.push(char::from(quote));
        Ok(result)
    }
}
impl PyTruth for Bytes {
    fn truthy(&self) -> PyResult<bool> {
        Ok(!self.is_empty())
    }
}
impl PyEq for Bytes {
    fn py_eq(&self, other: &Self) -> PyResult<bool> {
        Ok(self.0 == other.0)
    }
}
impl PyCompare for Bytes {
    fn py_cmp(&self, other: &Self) -> PyResult<Option<Ordering>> {
        Ok(Some(self.0.cmp(&other.0)))
    }
}
impl PyIdentity for Bytes {
    fn py_is(&self, other: &Self) -> PyResult<bool> {
        Ok(Arc::ptr_eq(&self.0, &other.0))
    }
    fn object_identity(&self) -> Option<usize> {
        Some(Arc::as_ptr(&self.0) as *const u8 as usize)
    }
}
impl PyKey for Bytes {
    const CANONICAL_HASH: bool = true;
    fn key_eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
    fn key_hash(&self) -> u64 {
        let mut state = DefaultHasher::new();
        self.hash_into(&mut state);
        state.finish()
    }
    fn hash_into<H: Hasher>(&self, state: &mut H) {
        // Distinguish binary keys from strings and numeric keys.
        state.write_u8(9);
        state.write_usize(self.0.len());
        state.write(&self.0);
    }
}
impl PyGraph for Bytes {
    const MAY_REACH: bool = false;
    fn reaches(&self, _: GraphId) -> PyResult<bool> {
        Ok(false)
    }
}
impl PyTransfer for Bytes {
    const ALWAYS_TRANSFERABLE: bool = true;
    fn ensure_transferable(&self) -> PyResult<()> {
        Ok(())
    }
}
