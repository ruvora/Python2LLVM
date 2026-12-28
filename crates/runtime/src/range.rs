use crate::{ErrorKind, PyError, PyResult};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PyRange {
    pub(crate) start: i64,
    pub(crate) stop: i64,
    pub(crate) step: i64,
}

impl PyRange {
    #[inline(always)]
    pub fn new(start: i64, stop: i64, step: i64) -> PyResult<Self> {
        if step == 0 {
            return Err(zero_step());
        }
        Ok(Self { start, stop, step })
    }

    pub fn len(&self) -> PyResult<i64> {
        let length = if self.step > 0 && self.start < self.stop {
            (self.stop as i128 - self.start as i128 - 1) / self.step as i128 + 1
        } else if self.step < 0 && self.start > self.stop {
            (self.start as i128 - self.stop as i128 - 1) / -(self.step as i128) + 1
        } else {
            0
        };
        i64::try_from(length).map_err(|_| PyError::overflow())
    }

    pub fn start(&self) -> i64 {
        self.start
    }

    pub fn stop(&self) -> i64 {
        self.stop
    }

    pub fn step(&self) -> i64 {
        self.step
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        (self.step > 0 && self.start >= self.stop) || (self.step < 0 && self.start <= self.stop)
    }

    pub fn contains(&self, value: i64) -> bool {
        let inside = if self.step > 0 {
            value >= self.start && value < self.stop
        } else {
            value <= self.start && value > self.stop
        };
        inside && (value as i128 - self.start as i128) % self.step as i128 == 0
    }

    #[inline]
    pub fn iter(&self) -> RangeIter {
        RangeIter {
            range: *self,
            current: self.start,
            finished: self.is_empty(),
        }
    }
}

pub struct RangeIter {
    range: PyRange,
    current: i64,
    finished: bool,
}

impl Iterator for RangeIter {
    type Item = PyResult<i64>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.finished {
            return None;
        }
        let value = self.current;
        if self.range.step == 1 {
            // For a unit step, iter() and each advance preserve
            // !finished => current < stop. Therefore current + 1 <= stop <=
            // i64::MAX, so this addition cannot wrap. All iterator state is
            // private and initialized only by PyRange::iter().
            self.current = self.current.wrapping_add(1);
            self.finished = self.current >= self.range.stop;
            return Some(Ok(value));
        }
        match self.current.checked_add(self.range.step) {
            Some(next) => {
                self.current = next;
                self.finished = if self.range.step > 0 {
                    next >= self.range.stop
                } else {
                    next <= self.range.stop
                };
            }
            None => self.finished = true,
        }
        Some(Ok(value))
    }
}

#[cold]
#[inline(never)]
fn zero_step() -> PyError {
    PyError::new(ErrorKind::ValueError, "range() arg 3 must not be zero")
}
