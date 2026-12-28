# Native arithmetic ranges

`range` has actual immutable native start/stop/step/length storage using
arbitrary-precision integers. Construction invokes each `__index__` once in
argument order. Iterators keep a native arithmetic cursor and remaining count;
they do not materialize a list or execute Python instructions. Forward and
reverse iterator type selection follows the target's C-long bounds.

Implemented behavior includes length and overflow, truth values, forward and
reverse iteration, arbitrary-size indexing, slicing, sequence equality,
membership, `count` and `index`. Exact int/bool searches use arithmetic; other
values preserve comparison callbacks and their order. A custom object may
compare equal to several elements, so `count` traverses all comparisons.
Fields are read-only and subclass creation is rejected.

The source differential covers empty and descending ranges, large integers,
slice normalization, iterator values, callback order, comparisons, repeated
equality callbacks and typed errors. It matches live CPython 3.14 and checked-in
golden output in debug and optimized native execution with the entry source
hidden, empty PATH and Python environment variables removed. The accompanying
regression run also passes 14 other selected source cases. Evidence and the
matching compiler/runtime fingerprint are recorded at
`target/web-compat/native-range-sys-flags-milestone.json`.

Structural range hashing, member/wrapper-descriptor reflection, first-class
slice objects and iterator reduction/state restoration remain unsupported.
This is a language/runtime feature, not proof of original framework execution.

The iterator compatibility rules were checked against the original
[CPython 3.14 range implementation](https://github.com/python/cpython/blob/v3.14.0/Objects/rangeobject.c)
and the local CPython 3.14.8 oracle; the native implementation uses Rust-owned
integer values and the existing runtime descriptor/call ABI.
