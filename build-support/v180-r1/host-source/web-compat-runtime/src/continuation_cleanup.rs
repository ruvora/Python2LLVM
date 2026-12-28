//! Unwind metadata for AOT Rust continuation labels. These tables contain no
//! Python operations: every body/condition/call remains compiled Rust code.
use crate::*;
use std::ops::ControlFlow;

#[derive(Clone, Copy, Debug)]
pub struct ContinuationBlock {
    pub cleanup: Option<usize>,
    pub pending: usize,
    pub handler: Option<usize>,
}
#[derive(Clone, Copy, Debug)]
pub struct ContinuationCleanup {
    pub entry: u32,
    pub parent: Option<usize>,
    pub depth: u32,
}
#[derive(Clone, Copy, Debug)]
pub struct ContinuationHandler {
    pub entry: u32,
    pub slot: usize,
    pub depth: u32,
}

fn handler_exception(heap: &Heap, owner: ObjectHandle, slot: usize) -> RuntimeResult<ObjectHandle> {
    let value = heap.resumable_get_temp(owner, slot)?;
    let exception = value
        .object()
        .ok_or(RuntimeError::Unsupported("native handler has no exception"))?;
    heap.exception_info(exception)?;
    Ok(exception)
}
pub fn continuation_enter_handler(
    heap: &Heap,
    owner: ObjectHandle,
    slot: usize,
) -> RuntimeResult<()> {
    heap.resumable_enter_exception(owner, handler_exception(heap, owner, slot)?)
}
pub fn continuation_handler_matches(
    heap: &Heap,
    owner: ObjectHandle,
    slot: usize,
    selector: Option<Value>,
) -> RuntimeResult<bool> {
    let error = RuntimeError::Raised(handler_exception(heap, owner, slot)?);
    match selector {
        Some(selector) => heap.matches_exception(&error, &selector),
        None => heap.bare_exception_match(&error),
    }
}
pub fn continuation_reraise_handler(
    heap: &Heap,
    owner: ObjectHandle,
    slot: usize,
) -> RuntimeResult<ControlFlow<ResumeOutcome, u32>> {
    Err(heap.raise_preserved(handler_exception(heap, owner, slot)?)?)
}
pub fn continuation_finish_handler(
    heap: &Heap,
    owner: ObjectHandle,
    slot: usize,
) -> RuntimeResult<ControlFlow<ResumeOutcome, u32>> {
    let exception = handler_exception(heap, owner, slot)?;
    if heap
        .resumable_info(owner)?
        .exceptions
        .last()
        .is_some_and(|(_, handle)| *handle == exception)
    {
        heap.resumable_leave_exception(owner)?;
    }
    heap.resumable_clear_temp(owner, slot)?;
    let flow = heap
        .resumable_pop_flow(owner)?
        .ok_or(RuntimeError::Unsupported(
            "native handler cleanup has no pending flow",
        ))?;
    match flow {
        ResumableFlow::Jump { pc, .. } => Ok(ControlFlow::Continue(pc)),
        ResumableFlow::Return(value) => Ok(ControlFlow::Break(ResumeOutcome::Return(value))),
        ResumableFlow::Raise(error) => {
            if let RuntimeError::Raised(exception) = &error {
                heap.raise_preserved(*exception)?;
            }
            Err(error)
        }
    }
}

fn leave_owned_exception(
    heap: &Heap,
    owner: ObjectHandle,
    flow: &ResumableFlow,
) -> RuntimeResult<()> {
    if let ResumableFlow::Raise(RuntimeError::Raised(exception)) = flow {
        if heap
            .resumable_info(owner)?
            .exceptions
            .last()
            .is_some_and(|(_, handle)| handle == exception)
        {
            heap.resumable_leave_exception(owner)?;
        }
    }
    Ok(())
}
fn discard_pending(
    heap: &Heap,
    owner: ObjectHandle,
    mut count: usize,
    mut incoming: ResumableFlow,
) -> RuntimeResult<ResumableFlow> {
    while heap.resumable_info(owner)?.pending_flows.len() > count {
        let old = heap
            .resumable_peek_flow(owner)?
            .ok_or(RuntimeError::Unsupported(
                "missing native pending cleanup flow",
            ))?;
        leave_owned_exception(heap, owner, &old)?;
        heap.resumable_pop_flow(owner)?;
        if matches!(&old,ResumableFlow::Raise(error) if !matches!(error,RuntimeError::Raised(_))) {
            // A Python cleanup cannot turn a compiler/runtime capability error
            // into a successful result or conceal it behind another exception.
            if let ResumableFlow::Raise(RuntimeError::Raised(exception)) = &incoming {
                heap.clear_exception(*exception)?;
            }
            incoming = old;
            count = 0;
        } else if let ResumableFlow::Raise(RuntimeError::Raised(exception)) = old {
            heap.clear_exception(exception)?;
        }
    }
    Ok(incoming)
}

pub fn continuation_enter_finally(heap: &Heap, owner: ObjectHandle) -> RuntimeResult<()> {
    if let Some(ResumableFlow::Raise(RuntimeError::Raised(exception))) =
        heap.resumable_peek_flow(owner)?
    {
        heap.resumable_enter_exception(owner, exception)?;
    }
    Ok(())
}

pub fn continuation_leave_finally(
    heap: &Heap,
    owner: ObjectHandle,
) -> RuntimeResult<ResumableFlow> {
    let flow = heap
        .resumable_peek_flow(owner)?
        .ok_or(RuntimeError::Unsupported(
            "finally has no pending native flow",
        ))?;
    leave_owned_exception(heap, owner, &flow)?;
    heap.resumable_pop_flow(owner)?;
    if let ResumableFlow::Raise(RuntimeError::Raised(exception)) = &flow {
        heap.raise_preserved(*exception)?;
    }
    Ok(flow)
}

pub fn continuation_finish_finally(
    heap: &Heap,
    owner: ObjectHandle,
) -> RuntimeResult<ControlFlow<ResumeOutcome, u32>> {
    match continuation_leave_finally(heap, owner)? {
        ResumableFlow::Jump { pc, .. } => Ok(ControlFlow::Continue(pc)),
        ResumableFlow::Return(value) => Ok(ControlFlow::Break(ResumeOutcome::Return(value))),
        ResumableFlow::Raise(error) => Err(error),
    }
}

pub fn continuation_finish_context(
    heap: &Heap,
    owner: ObjectHandle,
    slot: usize,
    after: u32,
    asynchronous: bool,
) -> RuntimeResult<ControlFlow<ResumeOutcome, u32>> {
    let original = heap
        .resumable_peek_flow(owner)?
        .ok_or(RuntimeError::Unsupported(
            "context has no pending native flow",
        ))?;
    let snapshot = (slot..slot + 3)
        .map(|index| heap.resumable_get_temp(owner, index))
        .collect::<RuntimeResult<Vec<_>>>()?;
    let flow = CapturedFlow::new(
        heap,
        match &original {
            ResumableFlow::Jump { .. } => Ok(Flow::Next),
            ResumableFlow::Return(value) => Ok(Flow::Return(value.clone())),
            ResumableFlow::Raise(error) => Err(error.clone()),
        },
    )?;
    let completed = if asynchronous {
        let entry = AsyncContextEntry::from_suspension_values(heap, &snapshot)?;
        complete_async_context(heap, &entry, flow)?
    } else {
        let entry = ContextEntry::from_suspension_values(heap, &snapshot)?;
        complete_context(heap, &entry, flow)?
    };
    heap.resumable_pop_flow(owner)?;
    for index in slot..slot + 3 {
        heap.resumable_clear_temp(owner, index)?;
    }
    match &completed.outcome {
        Ok(Flow::Next) => Ok(ControlFlow::Continue(match original {
            ResumableFlow::Jump { pc, .. } => pc,
            _ => after,
        })),
        Ok(Flow::Return(value)) => Ok(ControlFlow::Break(ResumeOutcome::Return(value.clone()))),
        Err(error) => Err(error.clone()),
        _ => Err(RuntimeError::Unsupported(
            "unexpected loop flow from a context cleanup",
        )),
    }
}

/// Route one compiled block's completed control flow through lexical cleanup.
/// Suspension itself never runs cleanup; an injected exception is routed only
/// when the resumed block returns that error.
pub fn continuation_route(
    heap: &Heap,
    owner: ObjectHandle,
    current: u32,
    result: RuntimeResult<ControlFlow<ResumeOutcome, u32>>,
    blocks: &[ContinuationBlock],
    cleanups: &[ContinuationCleanup],
    handlers: &[ContinuationHandler],
) -> RuntimeResult<Option<ResumeOutcome>> {
    let context = *blocks
        .get(current as usize)
        .ok_or(RuntimeError::Unsupported(
            "invalid native continuation block",
        ))?;
    let (incoming, pending) = match result {
        Ok(ControlFlow::Break(ResumeOutcome::Return(value))) => (ResumableFlow::Return(value), 0),
        Ok(ControlFlow::Break(suspended)) => return Ok(Some(suspended)),
        Ok(ControlFlow::Continue(pc)) => {
            let target = blocks.get(pc as usize).ok_or(RuntimeError::Unsupported(
                "invalid native continuation destination",
            ))?;
            let depth =
                target
                    .cleanup
                    .map(|index| {
                        cleanups.get(index).map(|entry| entry.depth).ok_or(
                            RuntimeError::Unsupported("invalid native cleanup destination"),
                        )
                    })
                    .transpose()?
                    .unwrap_or(0);
            (ResumableFlow::Jump { pc, depth }, target.pending)
        }
        Err(error) => (ResumableFlow::Raise(heap.contextual_error(error)), 0),
    };
    let handler_for = |flow: &ResumableFlow| -> RuntimeResult<Option<&ContinuationHandler>> {
        match (flow, context.handler) {
            (ResumableFlow::Raise(RuntimeError::Raised(_)), Some(index)) => {
                Ok(Some(handlers.get(index).ok_or(
                    RuntimeError::Unsupported("invalid native exception handler"),
                )?))
            }
            _ => Ok(None),
        }
    };
    let handler = handler_for(&incoming)?;
    let pending = handler.map_or(pending, |handler| {
        blocks
            .get(handler.entry as usize)
            .map_or(0, |context| context.pending)
    });
    // Keep enclosing finalizers' pending outcomes while a nested cleanup can
    // still replace this return/error with a local break or continue.
    let initial_depth = match &incoming {
        ResumableFlow::Jump { depth, .. } => *depth,
        _ => handler.map_or(0, |handler| handler.depth),
    };
    let pending = match context.cleanup.and_then(|index| cleanups.get(index)) {
        Some(cleanup) if cleanup.depth > initial_depth => blocks
            .get(cleanup.entry as usize)
            .ok_or(RuntimeError::Unsupported("invalid native cleanup entry"))?
            .pending
            .checked_sub(1)
            .ok_or(RuntimeError::Unsupported(
                "native cleanup entry has no pending flow",
            ))?,
        _ => pending,
    };
    let incoming = discard_pending(heap, owner, pending, incoming)?;
    let handler = handler_for(&incoming)?;
    let target_depth = match &incoming {
        ResumableFlow::Jump { depth, .. } => *depth,
        _ => handler.map_or(0, |handler| handler.depth),
    };
    if let Some(index) = context.cleanup {
        let cleanup = cleanups
            .get(index)
            .ok_or(RuntimeError::Unsupported("invalid native cleanup region"))?;
        if cleanup.depth > target_depth {
            heap.resumable_push_flow(owner, incoming)?;
            heap.resumable_set_pc(owner, cleanup.entry)?;
            return Ok(None);
        }
    }
    match incoming {
        ResumableFlow::Jump { pc, .. } => {
            heap.resumable_set_pc(owner, pc)?;
            Ok(None)
        }
        ResumableFlow::Return(value) => Ok(Some(ResumeOutcome::Return(value))),
        ResumableFlow::Raise(error) => {
            if let RuntimeError::Raised(exception) = &error {
                heap.raise_preserved(*exception)?;
                if let Some(handler) = handler {
                    heap.resumable_set_temp(owner, handler.slot, Value::Object(*exception))?;
                    heap.resumable_set_pc(owner, handler.entry)?;
                    return Ok(None);
                }
            }
            Err(error)
        }
    }
}
