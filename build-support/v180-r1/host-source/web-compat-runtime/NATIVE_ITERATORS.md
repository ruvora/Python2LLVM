# Native lazy builtins

`enumerate`, `map`, `zip` and `filter` are actual canonical builtin classes with
native traced iterator state. Construction obtains the input iterators without
consuming elements. There are no eager lists, source replays, Python execution
fallbacks, or substitute standard-library modules.

Each object retains its upstream iterator objects and callback through real GC
edges. Python callbacks and upstream pulls run outside heap-state borrows, using
the existing rooted native call ABI. The existing public host snapshot APIs and
the independent `itertools` implementations are preserved.

The implementation supports arbitrary-size integer `enumerate.start`, keyword
construction, normal self-iteration, deferred callback validation, and Python
3.14 strict `map`/`zip` checks. Inputs are pulled in order; a short later input
leaves earlier pulls consumed. Strict probes discard only the expected upstream
StopIteration and preserve other errors. Non-strict errors propagate the exact
exception object and value. A transient StopIteration does not permanently close
these wrapper objects.

`enumerate` reads and advances the live counter after the upstream pull, so a
source that reenters the same enumerate object receives the correct nested and
outer indices. `map` can likewise be reentered by its callback. `filter(None, x)`
and exact `filter(bool, x)` apply the normal truth protocol to input values.

`tests/native_iterators.rs` verifies large counters, reentry, strict partial
consumption, all-four StopIteration identity/resume, deferred callability and
GC retention/release. `compiler/tests/compat_native_iterators.rs` compares actual
source programs with CPython 3.14.8 golden/live output, in debug and optimized
native executables after hiding source files and clearing Python environment
variables and PATH. The separate unchanged original `re._constants` fixture
exercises real enumerate/zip together with actual native int subtypes.

Subtype payload layouts, complete constructor/method reflection, reduction and
state-restoration APIs are unfinished. Reduction/state methods explicitly return
Unsupported. Iterator wrappers deliberately have no permanent running or
exhaustion flag; the original upstream object's own state controls subsequent
pulls. The constructor/callback/GC source proofs establish this finite builtin
foundation, not complete original `re` or framework initialization.

Developer reference:
[CPython 3.14.8 enumerate](https://github.com/python/cpython/blob/v3.14.8/Objects/enumobject.c),
[map/filter/zip](https://github.com/python/cpython/blob/v3.14.8/Python/bltinmodule.c).
