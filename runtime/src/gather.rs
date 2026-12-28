use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};

use crate::{Coroutine, List, PyResult, Task, spawn};

pub struct GatherInput<T> {
    identity: usize,
    coroutine: Coroutine<T>,
}

impl<T> GatherInput<T> {
    pub fn new(identity: usize, coroutine: Coroutine<T>) -> Self {
        Self {
            identity,
            coroutine,
        }
    }
}

struct GatherResults<T: Clone + crate::PyGraph + 'static> {
    tasks: Rc<Vec<Task<T>>>,
    values: Vec<Option<PyResult<T>>>,
    remaining: usize,
    return_exceptions: bool,
    cancel_on_drop: bool,
}

impl<T: Clone + crate::PyGraph + 'static> GatherResults<T> {
    fn new(inputs: Vec<GatherInput<T>>, return_exceptions: bool) -> PyResult<Self> {
        let mut unique = BTreeMap::new();
        let mut tasks = Vec::new();
        for input in inputs {
            let task = if let Some(task) = unique.get(&input.identity) {
                Task::clone(task)
            } else {
                let task = spawn(input.coroutine)?;
                unique.insert(input.identity, task.clone());
                task
            };
            tasks.push(task);
        }
        let remaining = tasks.len();
        Ok(Self {
            tasks: Rc::new(tasks),
            values: vec![None; remaining],
            remaining,
            return_exceptions,
            cancel_on_drop: true,
        })
    }
}

impl<T: Clone + crate::PyGraph + 'static> Unpin for GatherResults<T> {}

impl<T: Clone + crate::PyGraph + 'static> Future for GatherResults<T> {
    type Output = PyResult<Vec<PyResult<T>>>;

    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        if let Err(error) = crate::cancellation_point() {
            for task in this.tasks.iter() {
                task.cancel();
            }
            return Poll::Ready(Err(error));
        }
        let mut first_error = None;
        for index in 0..this.tasks.len() {
            if this.values[index].is_some() {
                continue;
            }
            let mut task = this.tasks[index].clone();
            if let Poll::Ready(result) = Pin::new(&mut task).poll(context) {
                if !this.return_exceptions {
                    if let Err(error) = &result {
                        let order = this.tasks[index].completion_order().unwrap_or(u64::MAX);
                        if first_error
                            .as_ref()
                            .is_none_or(|(previous, _)| order < *previous)
                        {
                            first_error = Some((order, error.clone()));
                        }
                    }
                }
                this.values[index] = Some(result);
                this.remaining -= 1;
            }
        }
        if let Some((_, error)) = first_error {
            this.cancel_on_drop = false;
            return Poll::Ready(Err(error));
        }
        if this.remaining != 0 {
            return Poll::Pending;
        }
        this.cancel_on_drop = false;
        Poll::Ready(Ok(this
            .values
            .iter_mut()
            .map(|slot| slot.take().expect("completed gather input"))
            .collect()))
    }
}

impl<T: Clone + crate::PyGraph + 'static> Drop for GatherResults<T> {
    fn drop(&mut self) {
        if self.cancel_on_drop {
            for task in self.tasks.iter() {
                if !task.is_done() {
                    task.cancel();
                }
            }
        }
    }
}

pub fn gather<T: Clone + crate::PyGraph + 'static>(
    inputs: Vec<GatherInput<T>>,
) -> PyResult<Task<List<T>>> {
    let gather = GatherResults::new(inputs, false)?;
    let weak = Rc::downgrade(&gather.tasks);
    crate::task::spawn_gather(
        Coroutine::new(async move {
            let values = gather.await?;
            Ok(List::from_vec(
                values.into_iter().collect::<PyResult<Vec<_>>>()?,
            ))
        })
        .with_graph_trace(move |target| match weak.upgrade() {
            Some(tasks) => crate::PyGraph::reaches(&*tasks, target),
            None => Ok(false),
        }),
    )
}

pub fn gather_exceptions<
    T: Clone + crate::PyGraph + 'static,
    F: Fn(crate::PyError) -> T + 'static,
>(
    inputs: Vec<GatherInput<T>>,
    return_exceptions: bool,
    on_error: F,
) -> PyResult<Task<List<T>>> {
    let gather = GatherResults::new(inputs, return_exceptions)?;
    let weak = Rc::downgrade(&gather.tasks);
    crate::task::spawn_gather(
        Coroutine::new(async move {
            let values = gather.await?;
            Ok(List::from_vec(
                values
                    .into_iter()
                    .map(|value| match value {
                        Ok(value) => value,
                        Err(error) => on_error(error),
                    })
                    .collect(),
            ))
        })
        .with_graph_trace(move |target| match weak.upgrade() {
            Some(tasks) => crate::PyGraph::reaches(&*tasks, target),
            None => Ok(false),
        }),
    )
}
