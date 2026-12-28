use std::cell::RefCell;
use std::rc::Rc;

use crate::PyError;

struct ExceptionFrame {
    token: Rc<()>,
    error: Option<PyError>,
}

#[derive(Clone, Default)]
pub struct ExceptionContext {
    frames: Rc<RefCell<Vec<ExceptionFrame>>>,
    fallback: Option<Box<ExceptionContext>>,
}

impl ExceptionContext {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn enter(&self) -> ExceptionContextGuard {
        let previous = EXCEPTION_CONTEXT.with(|current| current.replace(self.clone()));
        ExceptionContextGuard { previous }
    }

    /// A resumed generator inherits its current caller's handled exception
    /// whenever its own suspended handler stack is empty.
    pub fn enter_inheriting(&self) -> ExceptionContextGuard {
        let previous = EXCEPTION_CONTEXT.with(|current| {
            let previous = current.borrow().clone();
            let mut entered = self.clone();
            entered.fallback = Some(Box::new(previous.clone()));
            current.replace(entered);
            previous
        });
        ExceptionContextGuard { previous }
    }

    fn active(&self) -> Option<PyError> {
        let frames = self.frames.borrow();
        if let Some(frame) = frames.last() {
            return frame.error.clone();
        }
        self.fallback.as_ref().and_then(|parent| parent.active())
    }
}

impl crate::PyGraph for ExceptionContext {
    fn reaches(&self, target: crate::GraphId) -> crate::PyResult<bool> {
        crate::graph::visit(
            crate::GraphId(Rc::as_ptr(&self.frames) as usize),
            target,
            || {
                for frame in self.frames.borrow().iter() {
                    if let Some(error) = &frame.error {
                        if crate::PyGraph::reaches(error, target)? {
                            return Ok(true);
                        }
                    }
                }
                Ok(false)
            },
        )
    }
}

pub struct ExceptionContextGuard {
    previous: ExceptionContext,
}

impl Drop for ExceptionContextGuard {
    fn drop(&mut self) {
        let _ = EXCEPTION_CONTEXT.try_with(|current| {
            current.replace(self.previous.clone());
        });
    }
}

thread_local! {
    static EXCEPTION_CONTEXT: RefCell<ExceptionContext> = RefCell::new(ExceptionContext::new());
}

/// Restores the enclosing exception context when the handler scope ends.
/// The thread-bound token prevents moving the guard to another thread.
#[must_use = "keep this guard alive for the exception handler scope"]
pub struct ExceptionGuard {
    token: Rc<()>,
    context: ExceptionContext,
}

pub fn active_exception() -> Option<PyError> {
    EXCEPTION_CONTEXT
        .try_with(|current| current.borrow().active())
        .ok()
        .flatten()
}

pub fn enter_exception(error: Option<PyError>) -> ExceptionGuard {
    let token = Rc::new(());
    let context = EXCEPTION_CONTEXT.with(|current| current.borrow().clone());
    context.frames.borrow_mut().push(ExceptionFrame {
        token: Rc::clone(&token),
        error,
    });
    ExceptionGuard { token, context }
}

impl Drop for ExceptionGuard {
    fn drop(&mut self) {
        let mut frames = self.context.frames.borrow_mut();
        if let Some(index) = frames
            .iter()
            .position(|frame| Rc::ptr_eq(&frame.token, &self.token))
        {
            frames.remove(index);
        }
    }
}
