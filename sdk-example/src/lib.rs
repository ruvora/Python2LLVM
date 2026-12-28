//! Statically linked reference SDK. Every exported handle owns its allocation;
//! callbacks run after all buffer locks have been released.
use std::sync::{Arc, Mutex};

use pyrustc_runtime::{
    Callable, ErrorKind, List, PyDisplay, PyEq, PyError, PyIdentity, PyResult, PyTruth,
    ThreadCallable, spawn_thread,
};

#[derive(Clone, Debug)]
pub struct Buffer {
    values: Arc<Mutex<Vec<f64>>>,
}

impl Buffer {
    fn snapshot(&self) -> PyResult<Vec<f64>> {
        self.values
            .lock()
            .map(|values| values.clone())
            .map_err(|_| PyError::runtime("SDK buffer lock is poisoned"))
    }
}

pub fn buffer_new(length: i64) -> PyResult<Buffer> {
    let length = usize::try_from(length)
        .map_err(|_| PyError::new(ErrorKind::ValueError, "buffer length must be nonnegative"))?;
    let mut values = Vec::new();
    values
        .try_reserve_exact(length)
        .map_err(|_| PyError::new(ErrorKind::ValueError, "buffer allocation is too large"))?;
    values.resize(length, 0.0);
    Ok(Buffer {
        values: Arc::new(Mutex::new(values)),
    })
}

pub fn buffer_from_list(values: List<f64>) -> PyResult<Buffer> {
    Ok(Buffer {
        values: Arc::new(Mutex::new(values.iter().collect::<PyResult<Vec<_>>>()?)),
    })
}

pub fn buffer_len(buffer: Buffer) -> PyResult<i64> {
    Ok(buffer
        .values
        .lock()
        .map_err(|_| PyError::runtime("SDK buffer lock is poisoned"))?
        .len() as i64)
}

pub fn buffer_get(buffer: Buffer, index: i64) -> PyResult<f64> {
    let values = buffer
        .values
        .lock()
        .map_err(|_| PyError::runtime("SDK buffer lock is poisoned"))?;
    let index = pyrustc_runtime::normalize_index(index, values.len())?;
    Ok(values[index])
}

pub fn buffer_set(buffer: Buffer, index: i64, value: f64) -> PyResult<()> {
    let mut values = buffer
        .values
        .lock()
        .map_err(|_| PyError::runtime("SDK buffer lock is poisoned"))?;
    let index = pyrustc_runtime::normalize_index(index, values.len())?;
    values[index] = value;
    Ok(())
}

pub fn buffer_sum(buffer: Buffer) -> PyResult<f64> {
    pyrustc_runtime::fresh_float(buffer.snapshot()?.into_iter().sum())
}

pub fn buffer_values(buffer: Buffer) -> PyResult<List<f64>> {
    Ok(List::from_vec(buffer.snapshot()?))
}

pub fn hypot(x: f64, y: f64) -> PyResult<f64> {
    pyrustc_runtime::fresh_float(x.hypot(y))
}

/// One Rust generic function, exposed with separate checked Python signatures.
/// Choosing an existing float preserves its NaN identity tag.
pub fn maximum<T: pyrustc_runtime::PyCompare>(left: T, right: T) -> PyResult<T> {
    if matches!(right.py_cmp(&left)?, Some(std::cmp::Ordering::Greater)) {
        Ok(right)
    } else {
        Ok(left)
    }
}

pub fn checked_sqrt(value: f64) -> PyResult<f64> {
    if value < 0.0 {
        Err(PyError::new(
            ErrorKind::ValueError,
            "sqrt requires a nonnegative value",
        ))
    } else {
        pyrustc_runtime::fresh_float(value.sqrt())
    }
}

static RETAINED: Mutex<Option<Buffer>> = Mutex::new(None);

pub fn retain_buffer(buffer: Buffer) -> PyResult<()> {
    let previous = RETAINED
        .lock()
        .map_err(|_| PyError::runtime("SDK retained buffer lock is poisoned"))?
        .replace(buffer);
    drop(previous);
    Ok(())
}

pub fn retained_buffer() -> PyResult<Buffer> {
    RETAINED
        .lock()
        .map_err(|_| PyError::runtime("SDK retained buffer lock is poisoned"))?
        .clone()
        .ok_or_else(|| PyError::new(ErrorKind::ValueError, "SDK has no retained buffer"))
}

pub fn clear_retained() -> PyResult<()> {
    let previous = RETAINED
        .lock()
        .map_err(|_| PyError::runtime("SDK retained buffer lock is poisoned"))?
        .take();
    drop(previous);
    Ok(())
}

pub fn apply(value: f64, callback: Callable<(f64,), f64>) -> PyResult<f64> {
    callback.call((value,))
}

pub fn apply_threaded(value: f64, callback: ThreadCallable<(f64,), f64>) -> PyResult<f64> {
    spawn_thread(move || callback.call((value,)))?.join()
}

pub fn map_buffer(buffer: Buffer, callback: Callable<(f64,), f64>) -> PyResult<Buffer> {
    let values = buffer
        .snapshot()?
        .into_iter()
        .map(|value| callback.call((value,)))
        .collect::<PyResult<Vec<_>>>()?;
    Ok(Buffer {
        values: Arc::new(Mutex::new(values)),
    })
}

impl PyDisplay for Buffer {
    fn py_repr(&self) -> PyResult<String> {
        Ok(format!(
            "Buffer({})",
            List::from_vec(self.snapshot()?).py_repr()?
        ))
    }
}
impl PyTruth for Buffer {
    fn truthy(&self) -> PyResult<bool> {
        Ok(buffer_len(self.clone())? != 0)
    }
}
impl PyEq for Buffer {
    fn py_eq(&self, other: &Self) -> PyResult<bool> {
        Ok(self.is(other) || self.snapshot()? == other.snapshot()?)
    }
}
impl PyIdentity for Buffer {
    fn py_is(&self, other: &Self) -> PyResult<bool> {
        Ok(self.is(other))
    }
}
impl Buffer {
    pub fn is(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.values, &other.values)
    }
}
impl pyrustc_runtime::PyTransfer for Buffer {
    fn ensure_transferable(&self) -> PyResult<()> {
        Ok(())
    }
}
impl pyrustc_runtime::PyGraph for Buffer {
    fn reaches(&self, _: pyrustc_runtime::GraphId) -> PyResult<bool> {
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retained_handles_preserve_identity_and_shared_changes() {
        let buffer = buffer_new(2).unwrap();
        retain_buffer(buffer.clone()).unwrap();
        buffer_set(buffer.clone(), 0, 3.0).unwrap();
        let retained = retained_buffer().unwrap();
        assert!(retained.is(&buffer));
        assert_eq!(buffer_sum(retained).unwrap(), 3.0);
        clear_retained().unwrap();
    }
    #[test]
    fn reentrant_callbacks_run_without_holding_the_buffer_lock() {
        let buffer = buffer_from_list(List::from_vec(vec![1.0, 2.0])).unwrap();
        let captured = buffer.clone();
        let callback = Callable::new(move |(value,)| {
            buffer_set(captured.clone(), 0, value)?;
            Ok(value * 2.0)
        });
        assert_eq!(
            buffer_sum(map_buffer(buffer.clone(), callback).unwrap()).unwrap(),
            6.0
        );
        assert_eq!(buffer_get(buffer, 0).unwrap(), 2.0);
    }
    #[test]
    fn callback_errors_and_native_threads_preserve_results() {
        let failure =
            Callable::new(|(_,): (f64,)| Err(PyError::new(ErrorKind::ValueError, "callback")));
        assert_eq!(
            apply(1.0, failure).unwrap_err().message().unwrap(),
            "callback"
        );
        let callback = ThreadCallable::new(|(value,)| Ok(value + 1.0));
        assert_eq!(apply_threaded(2.0, callback).unwrap(), 3.0);
    }
}
