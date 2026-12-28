# Native live dictionary views

Python `dict.keys()`, `dict.values()`, and `dict.items()` return actual
`dict_keys`, `dict_values`, and `dict_items` objects with canonical builtin type
identities. They retain a strong GC edge to their original dictionary and read
its current storage. Existing host `Heap.dict_items` and other snapshot APIs
keep their previous contract.

The views provide live length, truth, iteration, containment, representation,
and a fresh readonly `mappingproxy` over the actual dictionary through `.mapping`.
Forward and reverse iterators have their six distinct builtin type identities;
value and item iterators read replacements at each `next()`. A size-change
failure remains sticky. Exhausted iterators release their dictionary edge.
Reverse cursors distinguish ordinary deletion from `popitem`'s reusable tail
position. An internal items/items xor walk permits value comparisons to delete
later entries without incorrectly applying a public iterator's size guard.
The native serial cursor reads one entry at a time; it does not repeatedly copy
the dictionary. View length uses storage metadata without copying entries.

Keys and items support setlike equality, ordering, `|`, `&`, `-`, `^`, reflected
operators, and `isdisjoint`. Operators accept iterable operands, while rich
comparison accepts setlike objects. Item containment and comparison can handle
unhashable values; equal pairs cancel before hashing in items/items xor.
Result sets retain the native set key capability boundary. Arbitrary custom
hash protocols, boxed NaN identity, and frozenset hashing are separate gates.
Values retain identity equality and hashability. Keys and items are unhashable.
All three view types reject construction, subclassing, and weak references.

`mappingproxy.keys/items/values` delegate to the actual underlying dictionary
methods and preserve dictionary-subclass overrides. Their bound methods retain
the actual proxy receiver. View `.mapping` returns a new proxy each time; it
does not copy the dictionary.

The source oracle is pinned to CPython 3.14.8. Reference contracts are
[dictionary view objects](https://docs.python.org/3.14/library/stdtypes.html#dictionary-view-objects)
and the pinned [native implementation](https://github.com/python/cpython/blob/v3.14.8/Objects/dictobject.c).
Developer oracles never become part of generated native applications.

Validation includes [seven runtime tests](tests/dictionary_views.rs) for actual
types, finality/weakref/hashability, aliasing, cycle collection, iterator edge
release, live replacements, sticky errors, and callback-driven mutation with
collection. Three [source projects](../compiler/tests/compat_dictionary_views.rs)
cover live behavior, setlike algebra, and errors with checked CPython goldens.
All three source projects passed live reference/golden comparison and native
debug/optimized execution with renamed original source directories and an empty
PATH. The latest targeted runtime group passed 18 tests: seven view tests, four
container tests, and seven iterator tests. An earlier broader checkpoint passed
360 tests in 76 runtime suites, and the subsequent mappingproxy step passed its
six then-current view tests plus five namespace tests. These checkpoints are
recorded separately in `target/compat-modules/dictionary-views-evidence.json`.

The subsequent [getset descriptor foundation](GETSET_DESCRIPTORS.md) completes
`type(view).mapping` and its actual type-dictionary entry. Explicit descriptor
binding and instance access share that getter; its two source projects and the
three view projects pass a separate matching native verification.
Pickling/reduce, complete slot reflection, arbitrary custom
key hashing, and exact behavior under dictionary table compaction during
structural mutation remain separate boundaries. Existing native-frame
temporary pins can also retain objects until a call completes; these tests do
not claim CPython reference-count reclamation timing. Original FastAPI/Django
compilation and application execution retain their own verification gates.
