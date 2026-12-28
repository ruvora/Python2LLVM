# Native `_thread` foundation

`_thread` is a real native provider with actual `_thread.lock` and
`_thread.RLock` object kinds and canonical types. It is registered with built-in
module priority, uses the normal `sys.modules` cache, and exposes built-in
provenance. No Python interpreter, CPython DLL, or replacement `threading.py` is
used. The motivating original execution frontier was
`fastapi → starlette.status → warnings → _py_warnings → _thread`.

## Implemented and checked

- `allocate_lock`/`allocate`, `LockType`, `RLock`, and `error is RuntimeError`.
- Actual mutex/condition-variable synchronization, nonblocking acquisition,
  finite timeout and release. A regular lock can be released by a different
  native host thread. An RLock tracks the actual OS owner and recursion count.
- Bound native method descriptors for acquire/release/locked and context
  management; regular-lock historical aliases; RLock ownership/count and the
  normal saved-state tuple release/restore path used by `threading.Condition`.
- Windows OS thread IDs (`get_ident`, `get_native_id`), Linux pthread/native IDs,
  and the platform timeout maximum. With Python spawning unavailable,
  `_get_main_thread_ident` identifies the designated native execution thread.
- Acquisition conversions preserve Python callback order and exceptions. Native
  synchronization never holds a Heap borrow across a callback or wait.
- Both native lock kinds permit weak references. A trusted Rust host may retain
  the pure synchronization `Arc`; it does not retain the collected Python object
  and contains no Heap handles or Python values.

The Heap remains confined to its owner thread. Host tests send only the native
synchronization state across Rust threads. This does not enable Python objects,
callbacks or heaps to execute on a spawned thread.

## Evidence

`tests/thread_locks.rs`: 6 tests pass for actual contention/timeout, RLock owner
checks and saved-state restoration, canonical provider/type/cache identity,
weak-reference collection, callback collection and exception identity, and
nonfinite/zero timeout behavior.

`compiler/tests/compat_thread_locks.rs`: 3 source projects match the live locked
CPython 3.14.8 reference and recorded source-hashed golden output in native debug
and optimized builds. Original Python sources are renamed before native execution;
`PATH` is empty and Python environment variables are removed. The projects cover
normal locks/RLocks, context cleanup and recursive acquisition, saved-state tuples,
error precedence/text, conversion ordering and exception identity. NaN/infinity
are checked directly through the runtime API because the unrelated
`float('nan')` constructor is not yet implemented.

Logs and SHA receipt: `target/compat-modules/thread-provider-evidence.json`.
These checks do not establish successful execution of original FastAPI,
`_py_warnings`, or `threading`; the separate original executable probe establishes
the next actual initialization frontier.

## Remaining boundaries

Python thread spawning, joinable thread handles, shutdown/interpreter hooks,
interrupt delivery, thread-local storage and related `_thread` APIs explicitly
return `Unsupported`. Full original `threading` initialization is not supported
by this lock foundation alone. Lock subclasses are rejected as CPython does;
RLock subclass layouts remain explicitly unsupported. General private
`_acquire_restore` sequence/conversion inputs beyond the normal returned tuple,
complete method argument-error reflection, constructor deprecation warnings,
signal interruption of waits and full slot/doc/reduce reflection are unfinished.
The tested supported tuple path is not presented as complete private-API parity.

CPython oracle execution is developer-only. Native applications contain only
Rust code and their compiled module graph.

Reference contracts: [CPython `_thread` documentation](https://docs.python.org/3.14/library/_thread.html)
and the pinned [CPython 3.14.8 native implementation](https://github.com/python/cpython/blob/v3.14.8/Modules/_threadmodule.c).
The actual local 3.14.8 oracle output is the version-specific evidence; the
moving documentation URL may describe a newer 3.14 patch release.
