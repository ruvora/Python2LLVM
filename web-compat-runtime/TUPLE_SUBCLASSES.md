# Actual native tuple subtype storage

Every tuple remains an immutable native tuple payload. Exact tuples retain the
existing constructor and snapshot APIs; subtype payloads additionally trace their
actual class and optional instance dictionary. A tuple subtype is never allocated
as an ordinary `Instance` object. The strict compiler's separate tuple runtime
is unchanged.

`tuple.__new__(subclass, iterable)` performs real iteration once. CPython 3.14's
tuple constructor does not observe length hints. Exact tuple construction can
reuse an exact tuple identity, while constructing a subtype allocates a new
subtype. Converting or slicing a subtype and repeating it produces an exact tuple
as required. Methods, properties, user attribute hooks and dictionary replacement
operate on the actual subtype and shared dictionary.

Absent subtype slots provide a dictionary without weak references. Empty slots
preserve inherited dictionary capabilities, and nonempty tuple subtype slots
raise TypeError. Physical layout remains fixed after class attribute mutation.
Native tuple storage participates in GC through its elements, class and
dictionary, including cycles through those values.

Canonical tuple descriptors expose native iteration, indexing, length, repr,
concatenation, repetition, containment and comparisons. User overrides take
precedence on the ordinary source operations. The canonical numeric slots do not
preempt a right operand's reflected operation. Existing structural tuple keys
also accept tuple subtypes with canonical equality/hash semantics; explicit or
implicit unhashability is preserved.

The existing custom hashing/equality table capability boundary remains explicit.
Source slicing with an overridden `__getitem__` requires first-class slice
objects and remains unsupported. Recursive custom tuple repr remains an explicit
boundary; canonical tuple/container cycles use the existing recursion markers.
This phase does not add a complete pickle or tuple reflection API.

`tests/tuple_subclasses.rs` covers the actual payload, dictionary and class GC
edges, immutable snapshots, slot capabilities, constructors, structural keys,
and cyclic container behavior. The compiler corpus includes the byte-exact
original CPython 3.14.8 `IsoCalendarDate` class and its `_IsoCalendarDate`
alias/delete statements, preserving the original constructor, property, repr and
reduce algorithms. It tests that extracted original algorithm rather than
claiming full `_pydatetime` or framework startup.
