# Native GenericAlias subtype storage

Generic aliases retain their native origin, argument tuple, lazy parameter cache
and unpacked flag. `NativeGenericAliasInfo` and the existing `Heap.generic_alias`
and snapshot APIs keep their public contracts. A private storage wrapper adds the
actual subtype class, optional instance dictionary and physical named slots;
aliases are never allocated as ordinary `Instance` objects.

`GenericAlias.__new__` allocates the requested actual subtype and accepts the
native constructor's two positional arguments. Keyword arguments remain an
error even when a subtype defines a custom initializer. A source subclass can
call `super().__new__`, and its initializer receives the original arguments.
Fixed layout inheritance allows named slots and dictionaries, while weak
references remain available in empty-slot subtypes as well as exact aliases.
GC traces the original payload, subtype, dictionary and slot values.

Attribute forwarding is intentional: ordinary alias reads usually refer to the
origin, including `alias.__dict__`. They do not expose the subtype's own stored
attributes. `object.__getattribute__` reads the actual dictionary, slots and
descriptors, and writes target that storage. The alias protocol's reserved names
such as `__args__`, `__origin__` and `__class__` read the actual alias. Genuine
readonly member and getset descriptors preserve subclass overrides and normal
descriptor precedence. Source attribute hooks and special operation slots use
the actual subtype rather than its origin.

Existing parameter substitution and structural hashing limits remain explicit.
Native alias class reassignment, complete directory/reflection behavior and the
base alias's copy/reduction protocols are separate capabilities. A user-defined
reduction method is an ordinary compiled source method; it is not replaced by
an interpreter or a synthetic framework adapter.

The source corpus includes the unchanged original CPython 3.14.8
`_CallableGenericAlias` class and `_is_param_expr` helper from
`_collections_abc.py`, with a real `types.GenericAlias` import. Fixture metadata
records the original file hash, exact byte range and extracted bytes. Its native
constructor and representation algorithms are compared with CPython separately
from the full original `collections` initialization probe.
