//! Shared regex search progression over character or byte offsets.
use super::*;
use std::ops::Range;

#[derive(Debug)]
pub(super) struct SearchText {
    subject: Value,
    units: Vec<u32>,
    byte_offsets: Option<Vec<usize>>,
}

impl SearchText {
    pub(super) fn new(
        heap: &Heap,
        pattern: &NativeRegexPatternInfo,
        subject: &Value,
    ) -> RuntimeResult<Self> {
        let units = units(heap, subject)?;
        let byte_offsets = match subject {
            Value::Unicode(text) => {
                if matches!(&pattern.pattern, Value::Bytes(_)) {
                    return Err(RuntimeError::TypeError(
                        "cannot use a bytes pattern on a string-like object".into(),
                    ));
                }
                Some(text.char_indices().map(|(offset, _)| offset)
                    .chain(std::iter::once(text.len())).collect())
            }
            Value::Bytes(_) => {
                if matches!(&pattern.pattern, Value::Unicode(_)) {
                    return Err(RuntimeError::TypeError(
                        "cannot use a string pattern on a bytes-like object".into(),
                    ));
                }
                None
            }
            _ => unreachable!("validated regex subject"),
        };
        Ok(Self { subject: subject.clone(), units, byte_offsets })
    }

    pub(super) fn subject(&self) -> &Value {
        &self.subject
    }

    pub(super) fn is_bytes(&self) -> bool {
        matches!(&self.subject, Value::Bytes(_))
    }

    pub(super) fn units(&self) -> &[u32] {
        &self.units
    }

    pub(super) fn len(&self) -> usize {
        self.units.len()
    }

    fn range(&self, start: usize, end: usize) -> Range<usize> {
        match &self.byte_offsets {
            Some(offsets) => offsets[start]..offsets[end],
            None => start..end,
        }
    }

    pub(super) fn value(&self, start: usize, end: usize) -> Value {
        if start == 0 && end == self.len() {
            return self.subject.clone();
        }
        let range = self.range(start, end);
        match &self.subject {
            Value::Unicode(text) => Value::from(&text[range]),
            Value::Bytes(bytes) => Value::Bytes(bytes[range].into()),
            _ => unreachable!("validated regex subject"),
        }
    }
}

#[derive(Debug)]
pub(super) struct MatchCursor {
    next_start: usize,
    endpos: usize,
    must_advance: bool,
    exhausted: bool,
}

impl MatchCursor {
    pub(super) fn new(position: usize, endpos: usize) -> Self {
        Self { next_start: position, endpos, must_advance: false, exhausted: false }
    }

    pub(super) fn next(
        &mut self,
        plan: &RegexPlan,
        units: &[u32],
    ) -> RuntimeResult<Option<RegexMatchResult>> {
        if self.exhausted {
            return Ok(None);
        }
        let result = plan.execute_advancing(
            units, self.next_start, self.endpos, RegexMode::Search, self.must_advance,
        ).map_err(engine_error)?;
        if let Some(found) = &result {
            self.next_start = found.span.1;
            // An empty match blocks a second empty match at that offset, but
            // a nonempty alternative can still match at the same position.
            self.must_advance = found.span.0 == found.span.1;
        } else {
            self.exhausted = true;
        }
        Ok(result)
    }
}
