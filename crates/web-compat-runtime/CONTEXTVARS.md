# Native context-local execution

The core builtin `_contextvars` exports actual native `ContextVar`, `Token`,
`Context`, and `copy_context` values. Contexts and tokens are traced heap objects.
`Token.MISSING` has a canonical identity distinct from a stored `None` or an
explicitly stored `MISSING`. Tokens enforce used/variable/context checks in that
order and support the Python 3.14 context manager protocol.

Context copies share an immutable mapping owner in O(1). The first write to a
shared owner copies its mapping; values remain shallow aliases. Current and
entered contexts are GC roots, mapping keys retain their variables, and tokens
retain their previous values and context. Mapping iterators retain snapshots,
including their values, without retaining the original Context object. Context
comparison roots both immutable snapshots across user callbacks and collection.
Context is weak-referenceable; variables and tokens are not.

`Heap::context_scope` enters only a synchronous owner-thread action and restores
the previous context on ordinary return, error, or Rust unwinding. Returning a
lazy coroutine or generator from `Context.run` does not capture that context.
An executor selects the context when it later executes the body. Heap remains
`!Send` and `!Sync`; migrating these native contexts to another heap/thread is
outside this implementation's capability.

The ASGI/WSGI bridge copies the server caller's context once, then creates an
independent context per HTTP request and lifespan application. It enters that
context separately for initial calls, each coroutine/iterator resume, iterable
close, and error formatting, and exits before transport awaits. Lifespan context
changes do not implicitly become HTTP request context changes; `scope.state`
continues to be the explicit state-sharing channel.

The source regression compares CPython 3.14.8 with native debug and optimized
binaries, using independent source-hash goldens. HTTP regressions additionally
interleave a request suspended on a real disconnect receive with another request,
and exercise lifespan, WSGI iteration/close, and caller restoration. Execution
uses a hidden source file and empty PATH. These tests establish the finite native
core and executor integration, not execution of original FastAPI or Django.

Explicit remaining boundaries:

- No Python `asyncio.Task`, general scheduler, or external I/O integration is
  implied. `Context.run` is synchronous, as in Python.
- The original `contextvars.py` remains ordinary pinned source and depends on
  `_collections_abc`; the core provider does not replace that module or framework
  source with a mock.
- The first shared write is O(n), rather than CPython's persistent HAMT update.
  Context mapping iteration order is unspecified.
- Context nesting beyond 128 native entries and repr/equality recursion beyond
  32 operations return explicit native resource-boundary diagnostics. Recursive
  repr is not claimed to have full CPython recursion-marker behavior.
- Comparing independently copied maps containing NaN values requires boxed float
  identity and is explicitly unsupported; shared-map identity remains exact.
