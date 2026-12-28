//! Stable logical handles over a compact, movable array of live objects.
use super::{Object, ObjectHandle, RuntimeError, RuntimeResult, Slot};
use std::ops::{Index, IndexMut};

const VACANT: usize = usize::MAX;

pub(super) struct Arena {
    pub(super) entries: Vec<Slot>,
    pub(super) positions: Vec<usize>,
    next_generation: u64,
}

impl Arena {
    pub(super) fn new() -> Self {
        Self { entries: Vec::new(), positions: Vec::new(), next_generation: 1 }
    }

    #[inline]
    pub(super) fn get(&self, logical: usize) -> Option<&Slot> {
        self.entries.get(*self.positions.get(logical)?)
    }

    pub(super) fn insert(&mut self, object: Object, free: Option<usize>) -> RuntimeResult<(usize, u64)> {
        let generation = self.next_generation;
        self.next_generation = generation.checked_add(1).ok_or_else(|| {
            RuntimeError::OverflowError("object handle generation overflow".into())
        })?;
        let index = free.unwrap_or(self.positions.len());
        let position = self.entries.len();
        if free.is_some() {
            self.positions[index] = position;
        } else {
            self.positions.push(position);
        }
        self.entries.push(Slot { index, generation, object: Some(object), identity_anchor: None });
        Ok((index, generation))
    }

    pub(super) fn sweep(&mut self, marks: &[u64], free: &mut Vec<usize>) {
        let mut original = 0;
        let mut packed = 0;
        let free_before = free.len();
        self.entries.retain(|slot| {
            let alive = marks[original] != 0;
            original += 1;
            self.positions[slot.index] = if alive {
                let position = packed;
                packed += 1;
                position
            } else {
                free.push(slot.index);
                VACANT
            };
            alive
        });
        free[free_before..].sort_unstable();
        // Leave room for the next request and return the startup high-water
        // allocation when only a small fraction survives.
        if self.entries.capacity() / 4 > packed {
            self.entries.shrink_to(packed.saturating_mul(2));
        }
    }
}

#[inline]
pub(super) fn marked_generation(positions: &[usize], marks: &[u64], logical: usize) -> u64 {
    positions.get(logical).and_then(|position| marks.get(*position)).copied().unwrap_or(0)
}

#[inline]
pub(super) fn is_marked(positions: &[usize], marks: &[u64], handle: ObjectHandle) -> bool {
    marked_generation(positions, marks, handle.slot) == handle.generation
}

impl Index<usize> for Arena {
    type Output = Slot;

    #[inline]
    fn index(&self, index: usize) -> &Slot {
        &self.entries[self.positions[index]]
    }
}

impl IndexMut<usize> for Arena {
    #[inline]
    fn index_mut(&mut self, index: usize) -> &mut Slot {
        &mut self.entries[self.positions[index]]
    }
}
