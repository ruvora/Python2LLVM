use super::{Heap, Object, ObjectHandle, ObjectKind, RuntimeError, RuntimeResult, State};
use serde_json::json;
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct StartupAllocationProfile {
    totals: HashMap<(Option<ObjectHandle>, ObjectKind), u64>,
    sources: HashMap<ObjectHandle, (String, String)>,
}

impl StartupAllocationProfile {
    pub(super) fn enabled() -> Option<Self> {
        std::env::var_os("PYRUSTC_TRACE_STARTUP_ALLOCATIONS")
            .is_some_and(|value| value == "1")
            .then(Self::default)
    }
}

impl State {
    pub(super) fn record_startup_allocation(&mut self, object: &Object) {
        let Some(profile) = &mut self.startup_allocations else {
            return;
        };
        let code = self
            .frames
            .iter()
            .rev()
            .find_map(|frame| frame.source.as_ref().map(|source| source.code));
        if let Some(handle) = code {
            if !profile.sources.contains_key(&handle) {
                if let Some(Object::Code(code)) = self
                    .slots
                    .get(handle.slot)
                    .and_then(|slot| slot.object.as_ref())
                {
                    let name = &code.metadata;
                    profile
                        .sources
                        .insert(handle, (name.filename.clone(), name.qualname.clone()));
                }
            }
        }
        *profile.totals.entry((code, object.kind())).or_default() += 1;
    }
}

impl Heap {
    pub fn trace_memory_profile(&self, point: &str) -> RuntimeResult<()> {
        let state = self.state.try_borrow().map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        // The allocator snapshot precedes any allocations made by the report.
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        let allocator = {
            // GNU libc fills an owned statistics struct and retains no references.
            let info = unsafe { libc::mallinfo2() };
            json!({"arena_bytes": info.arena, "mmap_bytes": info.hblkhd,
                "in_use_bytes": info.uordblks, "free_chunks_bytes": info.fordblks,
                "top_releasable_bytes": info.keepcost})
        };
        #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
        let allocator = serde_json::Value::Null;
        let mut objects = HashMap::<ObjectKind, usize>::new();
        for slot in &state.slots.entries {
            if let Some(object) = &slot.object {
                *objects.entry(object.kind()).or_default() += 1;
            }
        }
        let kinds: std::collections::BTreeMap<_, _> = objects.into_iter()
            .map(|(kind, count)| (format!("{kind:?}"), count)).collect();
        let slot_bytes = std::mem::size_of::<super::Slot>();
        let index_bytes = std::mem::size_of::<usize>();
        eprintln!("pyrustc_heap_memory {}", json!({
            "point": point, "allocated_objects": state.slots.entries.len(),
            "objects_by_kind": kinds, "occupied_inline_bytes": state.slots.entries.len() * slot_bytes,
            "object_capacity_bytes": state.slots.entries.capacity() * slot_bytes,
            "logical_index_bytes": state.slots.positions.capacity() * index_bytes,
            "free_index_bytes": state.free.capacity() * index_bytes,
            "root_count": state.roots.len(), "frame_count": state.frames.len(),
            "registered_modules": state.module_definitions.len(), "cached_code_objects": state.code_objects.len(),
            "cached_builtin_types": state.builtin_types.len(), "interned_strings": state.interned_strings.len(),
            "glibc_allocator": allocator,
        }));
        Ok(())
    }

    /// Reports startup allocations once, after app initialization and lifespan
    /// startup. Attribution is to the closest active source frame.
    pub fn finish_startup_allocation_profile(&self) -> RuntimeResult<()> {
        let profile = {
            let mut state = self
                .state
                .try_borrow_mut()
                .map_err(|_| RuntimeError::BorrowConflict)?;
            state.owner()?;
            state.startup_allocations.take()
        };
        let Some(profile) = profile else {
            return Ok(());
        };
        let mut counts: Vec<_> = profile.totals.into_iter().collect();
        counts.sort_unstable_by_key(|(_, count)| std::cmp::Reverse(*count));
        let total: u64 = counts.iter().map(|(_, count)| count).sum();
        let rows: Vec<_> = counts.into_iter().map(|((code, kind), count)| {
            let source = code.and_then(|handle| profile.sources.get(&handle));
            json!({"file": source.map(|(file, _)| file), "function": source.map(|(_, name)| name),
                "kind": format!("{kind:?}"), "allocations": count})
        }).collect();
        eprintln!(
            "pyrustc_startup_allocations {}",
            json!({"total": total, "rows": rows})
        );
        Ok(())
    }
}
