#![feature(coroutine_trait)]

/// Build identity checked by the compiler before loading a runtime archive.
pub const ABI_FINGERPRINT: &str = env!("PYRUSTC_RUNTIME_ABI");
#[used]
pub static ABI_MARKER: &str = concat!(
    "pyrustc-runtime-abi/",
    env!("PYRUSTC_RUNTIME_ABI"),
    "/target/",
    env!("PYRUSTC_RUNTIME_TARGET"),
    "/end"
);

mod arguments;
mod builtins;
mod bytes;
mod callable;
mod dict;
mod dict_view;
mod error;
mod exception_state;
mod flow;
mod gather;
mod generator;
mod global;
mod graph;
mod key;
mod list;
mod list_borrow;
mod module;
mod numeric;
mod object;
mod owned_list;
mod owned_map;
mod payload;
mod range;
mod strings;
mod task;
mod thread;
mod traced_iterator;
mod transfer;
mod tuple;
mod union;
mod value;

pub use bytes::*;
pub use dict::{Dict, DictIter, Set, SetIter};
pub use dict_view::DictView;
pub use error::{
    ErrorKind, ExceptionArgument, Frame, PyError, PyResult, allocate_subclass_exception,
    construct_exception, construct_subclass_exception, exception_keyword_error, read_local,
};
pub use error::{attribute_context_local, attribute_context_send};
pub use exception_state::{
    ExceptionContext, ExceptionContextGuard, ExceptionGuard, active_exception, enter_exception,
};
pub use flow::*;
pub use gather::{GatherInput, gather, gather_exceptions};
pub use generator::*;
pub use global::{Global, WeakGlobal};
pub use graph::{GraphId, PyGraph, graph_checked};
pub use key::PyKey;
pub use list::{List, ListAppendBatch, ListIter, LockedListIter, normalize_index, slice_positions};
pub use list_borrow::*;
pub use module::*;
pub use numeric::*;
pub use object::*;
pub use owned_list::OwnedList;
pub use owned_map::{OwnedDict, OwnedIntDict, OwnedIntSet, OwnedSet};
pub use payload::ExceptionFields;
pub use range::{PyRange, RangeIter};
pub use strings::*;
pub use task::{
    Cancellable, Coroutine, Task, cancellable, cancellation_point, run, sleep, spawn, yield_now,
};
pub use thread::{Queue, Thread, spawn_thread};
pub use traced_iterator::*;
pub use transfer::{PyTransfer, ensure_transferable};
pub use tuple::{PyTuple, TupleIter};
pub use union::*;
pub use value::*;

use std::io::Write;

pub fn print(values: &[&dyn PyDisplay]) -> PyResult<()> {
    let strings: PyResult<Vec<String>> = values.iter().map(|value| value.py_str()).collect();
    print_strings(&strings?)
}

pub fn print_strings(values: &[String]) -> PyResult<()> {
    print_with(values, " ", "\n")
}

pub fn print_with(values: &[String], separator: &str, ending: &str) -> PyResult<()> {
    let text = values.join(separator) + ending;
    std::io::stdout().lock().write_all(text.as_bytes())?;
    Ok(())
}

pub fn finish(result: PyResult<()>) {
    if let Err(error) = result {
        let _ = writeln!(std::io::stderr().lock(), "{error}");
        std::process::exit(1);
    }
}

pub fn prepare_finish(result: PyResult<()>) -> Result<(), String> {
    result.map_err(|error| error.to_string())
}

pub fn finish_prepared(result: Result<(), String>) {
    if let Err(error) = result {
        let _ = writeln!(std::io::stderr().lock(), "{error}");
        std::process::exit(1);
    }
}

pub fn missing_return<T>(function: &str) -> PyResult<T> {
    Err(PyError::new(
        ErrorKind::TypeError,
        format!("function {function:?} completed without returning its declared result"),
    ))
}

pub fn assert_value(condition: bool, message: &str) -> PyResult<()> {
    if !condition {
        return Err(PyError::new(ErrorKind::AssertionError, message));
    }
    Ok(())
}
pub use arguments::*;
pub use builtins::*;
pub use callable::*;
