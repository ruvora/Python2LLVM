# Native type dictionaries and owner annotations

`Heap.type_dictionary(type)` materializes the actual type attribute dictionary
once. Raw `get_attr`/`set_attr`/`remove_attr` and subsequent dictionary mutations
use that same object. `Type.__dict__` returns a native, read-only `mappingproxy`
which holds the live dictionary, not a copied snapshot. Separate proxy objects
may share that storage. A `__classdictcell__` supplied to `type.__new__` must be a
real cell; construction replaces its contents with this actual dictionary and
consumes the namespace key. A metaclass that omits the key leaves the original
namespace cell untouched. `__qualname__` is consumed into a managed type slot;
an unrelated raw `__name__` namespace key remains separate from the type name.

The proxy supports item lookup, containment, length, truth, live iteration,
dictionary comparison delegation, representation, `get()` and copied `copy()`
results. Item assignment and attribute writes are rejected. Iterators retain
the dictionary and use its insertion serials and mutation checks. The native
constructor currently supports an actual dictionary or another native proxy;
arbitrary mapping backends, live dictionary-view objects (`keys/items/values`),
union/reversed protocols and complete method-descriptor introspection remain
explicitly unimplemented. Dictionary-backed proxies are unhashable through the
dictionary-key API; the general Python `hash()` builtin is a separate boundary.

Module and heap-type `__annotations__` / `__annotate__` attribute access follows
the CPython 3.14 owner rules. Modules keep public keys; types distinguish public
raw overrides from `__annotations_cache__` and `__annotate_func__`. Raw namespace
writes deliberately bypass setter policy. Values assigned to owner annotations
may be arbitrary objects; annotation callbacks must return an actual dictionary
and run with format `1`. Success is cached, while failures and invalid return
values are retried. A module's actual current `__spec__._initializing` value is
checked before evaluation, including user descriptors and errors; initializing
modules return uncached results. Ordinary type annotation caches do not fall
back to base caches. Metaclass descriptors take their normal precedence.

Callbacks run outside arena borrows and keep owners, callbacks and results
rooted across collection. Conditional recursive evaluation is allowed. A shared
native safety guard rejects more than 32 active annotation callback evaluations
with explicit `Unsupported`. This is a native stack-resource boundary, not an
implementation of Python's configurable recursion limit or `RecursionError`.
Complete builtin type dictionaries and general type layout/subclass behavior
remain outside this finite implementation.

Validation: `tests/namespaces.rs` compares all 70 owner mutation/storage cases
with the independent CPython 3.14.8 fixture in
`tests/fixtures/annotation_owner_cpython314.json`. Regenerate it with
`py -3.14 web-compat-runtime/tests/annotation_owner_oracle.py --output <path>`.
Additional native tests cover real dictionary aliases, cell replacement,
managed names, proxy mutation/iteration, collection, initialization callbacks,
failure identity/retry, conditional reentry and cycle safety.
