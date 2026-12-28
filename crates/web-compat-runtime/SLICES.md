# Native list slice mutation

The compatibility compiler lowers list slice assignment and deletion directly
to native `set_slice` and `delete_slice` calls. No Python interpreter or source
evaluator is used. Ordinary indexed assignment and the typed runtime are
unchanged.

Assignment evaluates the RHS, receiver, and lower/upper/step expressions in
Python source order. The native operation roots every operand, checks the
receiver, and converts bounds in step/start/stop order. A zero step fails before
the RHS is iterated. Conversion callbacks may change the target list.

RHS materialization follows CPython 3.14 `PySequence_Fast`: exact lists and
tuples are copied without user iteration; other values acquire an iterator,
iterate that iterator, observe its length hint, then collect values. Only a
TypeError during the first iterator acquisition is replaced by the slice
assignment error. Later iterator/hint errors retain identity. User mutations
remain if collection or extended-length validation fails.

Bounds are normalized against the target's current length after collection.
Unit stride can grow or shrink a list; extended slices require equal lengths.
The native list object retains identity, including self-assignment, reverse
self-assignment and cycles. Deletion supports positive and negative strides.
Snapshot values and incoming values remain rooted during callbacks and GC.

Custom receivers and dictionary slice keys require a first-class slice object
and currently return an explicit internal Unsupported error. Augmented slice
assignment is diagnosed at compilation until that object can preserve the
exact get/in-place/set sequence. Deprecated bool returns from `__index__` are
also explicitly unsupported; ordinary bool bounds are accepted.

Validation includes the original Django dependency idiom
`root[:] = [root, root, None, None]`, callback ordering and partial mutations,
216 bound/step combinations, reverse deletion, self aliases and cycle GC.
The source fixture is compiled in debug and optimized modes and compared with
CPython 3.14 with an empty executable PATH. Tests and evidence are recorded
separately from original framework execution.

Semantics reference:
[CPython 3.14.8 listobject.c](https://github.com/python/cpython/blob/v3.14.8/Objects/listobject.c),
[CPython 3.14.8 abstract.c](https://github.com/python/cpython/blob/v3.14.8/Objects/abstract.c).
