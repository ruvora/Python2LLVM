//! Split async-with phases. Rust RootGuards exist only during one native step;
//! the compiler stores their plain Values in the resumable owner's traced temps.
use super::*;
use crate::{ResumableFlow, ResumeOutcome};
use std::ops::ControlFlow;

pub struct AsyncContextEnter {
    pub manager: RootGuard,
    pub exit: RootGuard,
    pub awaitable: RootGuard,
    pub iterator: RootGuard,
}
pub struct AsyncContextAwait {
    pub awaitable: RootGuard,
    pub iterator: RootGuard,
}
/// Contextual TypeError is used only for a missing await protocol. Errors from
/// __await__ binding, invocation, or its invalid iterator result stay original.
pub fn get_async_context_await_iterator(
    heap: &Heap,
    value: Value,
    entering: bool,
) -> RuntimeResult<RootGuard> {
    let _value = heap.root(value.clone())?;
    let intrinsic = match value.object() {
        Some(h) => matches!(
            heap.kind(h)?,
            ObjectKind::Coroutine
                | ObjectKind::AsyncGeneratorASend
                | ObjectKind::AsyncGeneratorAThrow
                | ObjectKind::AnextAwaitable
        ),
        None => false,
    };
    if !intrinsic && !crate::async_protocol::has_async_slot(heap, &value, "__await__")? {
        return Err(RuntimeError::TypeError(format!(
            "'async with' received an object from {} that does not implement __await__: {}",
            if entering { "__aenter__" } else { "__aexit__" },
            crate::async_protocol::type_name(heap, &value)?
        )));
    }
    crate::get_await_iterator(heap, value)
}
/// Resolve exit before enter, then call enter and acquire its iterator once.
/// Failure leaves no entered context and never invokes this manager's exit.
pub fn acquire_async_context_enter(
    heap: &Heap,
    manager: Value,
) -> RuntimeResult<AsyncContextEnter> {
    let root = heap.root(manager.clone())?;
    let class = heap.type_of(&manager)?;
    let _class = heap.root(Value::Object(class))?;
    let exit = bind_async_special(heap, &manager, class, "__aexit__")?;
    let enter = bind_async_special(heap, &manager, class, "__aenter__")?;
    let awaitable = call_bound(heap, &enter, vec![])?;
    let iterator = get_async_context_await_iterator(heap, awaitable.get()?, true)?;
    Ok(AsyncContextEnter {
        manager: root,
        exit,
        awaitable,
        iterator,
    })
}
fn snapshot_range(slot: usize) -> RuntimeResult<std::ops::Range<usize>> {
    Ok(slot..slot.checked_add(3).ok_or(RuntimeError::Unsupported(
        "invalid async-context snapshot range",
    ))?)
}
fn entry(heap: &Heap, owner: ObjectHandle, slot: usize) -> RuntimeResult<ContextEntry> {
    let values = snapshot_range(slot)?
        .map(|i| heap.resumable_get_temp(owner, i))
        .collect::<RuntimeResult<Vec<_>>>()?;
    ContextEntry::from_suspension_values(heap, &values)
}
fn original(heap: &Heap, owner: ObjectHandle) -> RuntimeResult<ResumableFlow> {
    heap.resumable_peek_flow(owner)?
        .ok_or(RuntimeError::Unsupported(
            "async context has no pending native flow",
        ))
}
fn normalized_original(heap: &Heap, owner: ObjectHandle) -> RuntimeResult<ResumableFlow> {
    let flow = original(heap, owner)?;
    if let ResumableFlow::Raise(error) = flow {
        let prepared = heap.contextual_error(error);
        let flow = ResumableFlow::Raise(prepared);
        // Register normalized raw language errors in the same pending position.
        heap.resumable_pop_flow(owner)?;
        heap.resumable_push_flow(owner, flow.clone())?;
        Ok(flow)
    } else {
        Ok(flow)
    }
}
fn pending_exception(flow: &ResumableFlow) -> Option<ObjectHandle> {
    match flow {
        ResumableFlow::Raise(RuntimeError::Raised(e)) => Some(*e),
        _ => None,
    }
}
fn internal(flow: &ResumableFlow) -> bool {
    matches!(flow,ResumableFlow::Raise(error)if !matches!(error,RuntimeError::Raised(_)))
}
fn commit(
    heap: &Heap,
    owner: ObjectHandle,
    slot: usize,
    flow: &ResumableFlow,
) -> RuntimeResult<()> {
    if let Some(exception) = pending_exception(flow) {
        if !heap
            .resumable_info(owner)?
            .exceptions
            .last()
            .is_some_and(|(_, h)| *h == exception)
        {
            return Err(RuntimeError::Unsupported(
                "async context exit lost its owned exception scope",
            ));
        }
        heap.resumable_leave_exception(owner)?;
        heap.clear_exception(exception)?;
    }
    heap.resumable_pop_flow(owner)?
        .ok_or(RuntimeError::Unsupported(
            "async context exit lost its pending flow",
        ))?;
    for index in snapshot_range(slot)? {
        heap.resumable_clear_temp(owner, index)?;
    }
    Ok(())
}
/// Start exit with its real pending exception active. That owned exception is
/// traced by the resumable object while the exit await iterator is suspended.
/// An error here is already contextualized and committed; route it directly.
pub fn acquire_async_context_exit(
    heap: &Heap,
    owner: ObjectHandle,
    slot: usize,
) -> RuntimeResult<AsyncContextAwait> {
    let _owner = heap.root(Value::Object(owner))?;
    let entry = entry(heap, owner, slot)?;
    let flow = normalized_original(heap, owner)?;
    let arguments = if let Some(exception) = pending_exception(&flow) {
        heap.resumable_enter_exception(owner, exception)?;
        let info = heap.exception_info(exception)?;
        vec![
            Value::Object(heap.type_of(&Value::Object(exception))?),
            Value::Object(exception),
            info.traceback.map(Value::Object).unwrap_or(Value::None),
        ]
    } else {
        vec![Value::None; 3]
    };
    let result = (|| {
        let awaitable = call_bound(heap, &entry.exit, arguments)?;
        let iterator = get_async_context_await_iterator(heap, awaitable.get()?, false)?;
        Ok(AsyncContextAwait {
            awaitable,
            iterator,
        })
    })();
    match result {
        Ok(acquired) => Ok(acquired),
        Err(error) => Err(fail_async_context_exit(heap, owner, slot, error)?),
    }
}
/// An exit invocation/acquisition/drive failure ends this cleanup. Capture its
/// context while the original body exception is still active, then release the
/// scope, pending flow and three snapshot values. Internal errors stay primary.
pub fn fail_async_context_exit(
    heap: &Heap,
    owner: ObjectHandle,
    slot: usize,
    error: RuntimeError,
) -> RuntimeResult<RuntimeError> {
    let _owner = heap.root(Value::Object(owner))?;
    let flow = original(heap, owner)?;
    let error = if internal(&flow) {
        if let RuntimeError::Raised(e) = error {
            heap.clear_exception(e)?;
        }
        let ResumableFlow::Raise(error) = flow.clone() else {
            unreachable!()
        };
        error
    } else {
        heap.contextual_error(error)
    };
    commit(heap, owner, slot, &flow)?;
    match error {
        RuntimeError::Raised(e) => heap.raise_preserved(e),
        other => Ok(other),
    }
}
/// Complete one already-awaited exit. Only a Python exception tests the exit
/// result's truth value. Normal return/jump and internal failures never do.
pub fn finish_async_context_exit(
    heap: &Heap,
    owner: ObjectHandle,
    slot: usize,
    after: u32,
    result: Value,
) -> RuntimeResult<ControlFlow<ResumeOutcome, u32>> {
    let _owner = heap.root(Value::Object(owner))?;
    let _result = heap.root(result.clone())?;
    let flow = original(heap, owner)?;
    if internal(&flow) {
        let ResumableFlow::Raise(error) = flow.clone() else {
            unreachable!()
        };
        commit(heap, owner, slot, &flow)?;
        return Err(error);
    }
    let suppress = if pending_exception(&flow).is_some() {
        match truthy(heap, &result) {
            Ok(value) => value,
            Err(error) => return Err(fail_async_context_exit(heap, owner, slot, error)?),
        }
    } else {
        false
    };
    commit(heap, owner, slot, &flow)?;
    if suppress {
        return Ok(ControlFlow::Continue(after));
    }
    match flow {
        ResumableFlow::Jump { pc, .. } => Ok(ControlFlow::Continue(pc)),
        ResumableFlow::Return(value) => Ok(ControlFlow::Break(ResumeOutcome::Return(value))),
        ResumableFlow::Raise(RuntimeError::Raised(e)) => Err(heap.raise_preserved(e)?),
        ResumableFlow::Raise(error) => Err(error),
    }
}
