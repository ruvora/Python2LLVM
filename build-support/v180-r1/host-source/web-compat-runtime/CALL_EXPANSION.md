# Native argument and dictionary expansion

`ExpandedCall` is a rooted native builder. It assembles values and invokes a
compiled native callable; it does not evaluate Python source or run bytecode.
Its public operations are `new`, `positional`, `keyword`, `star`, `mapping` and
consuming `invoke`. It owns the callable, positional arguments and keyword
dictionary until invocation finishes. The returned root then owns its result.

The compiler evaluates the callee first, positional expressions before keyword
expressions, and each expression once. A sole positional `*value` is expanded
after keyword and `**` processing; mixed and multiple positional stars expand
as they are encountered. The caller supplies this distinction through
`star(value, single)`. CPython 3.14's sole-star conversion does not invoke user
length-hint hooks; mixed expansion consults the original source's hint. User
iteration failures keep their original exception identity.

Call `**mapping` rejects duplicates before the corresponding item lookup and
defers non-string keyword rejection until invocation. A custom `keys()` result
which is an actual list remains live during merging, so key replacement, append
and removal by `__getitem__` are visible. Other iterable results are collected
before any item lookup, preserving iterator/hint callback order. Every collected
key is rooted across subsequent callbacks and explicit collection.

The CPython call-expansion error rules intentionally replace internal mapping
`AttributeError` with the call's mapping error. A `KeyError` with exactly one
argument becomes the duplicate-key diagnostic; empty or multiple-argument
`KeyError` keeps its identity. Mutable function/type module metadata contributes
to error prefixes, while native function private environments are not exposed.

`Heap.dictionary_merge_into(destination, mapping)` reuses the same key protocol
for dictionary-display unpacking. It overwrites duplicate keys and accepts all
currently supported dictionary-key types. It preserves `KeyError` and other
item errors; `AttributeError` becomes `'<type>' object is not a mapping`. Partial
insertion remains present on failure. Destination, mapping, collected keys and
values remain traced throughout callbacks. These two operations preserve their
different language rules rather than sharing call-keyword validation.

This implementation inherits the runtime's explicit boundaries for arbitrary
user hashing/equality, tuple/NaN keys and native layout subclasses. It does not
claim complete Python call binding or builtin signatures beyond the existing
native callable support. Independent developer-only CPython 3.14 oracles and
their exact fixtures live in `tests/expansion_oracle.py` and
`tests/dictionary_merge_oracle.py`; they are never native app dependencies.
`tests/expansion.rs` additionally checks fresh identity keys, result ownership,
partial failures, exception identity and release of temporary roots.
