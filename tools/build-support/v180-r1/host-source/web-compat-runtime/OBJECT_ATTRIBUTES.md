# Native object attribute dispatch

Ordinary instances, typed exceptions and type objects dispatch class-level
`__getattribute__`, `__getattr__`, `__setattr__` and `__delattr__` hooks. The
dispatcher performs special lookup on the actual class or metaclass, without
consulting per-instance hook shadows. Only AttributeError and its subclasses
permit a get fallback. The suppressed error is cleared before `__getattr__`;
other failures keep their actual identity. Setter/deleter return values are
ignored, matching Python assignment syntax.

`Heap.object_getattribute/object_setattr/object_delattr` and the corresponding
type helpers expose raw default behavior. Canonical object/type base slots call
these defaults directly, bypassing user hook dispatch and get fallback. Default
lookup retains data-descriptor precedence, actual dictionary storage and normal
non-data binding. A direct base call preserves a property getter's unset error
context, while normal attribute syntax supplies missing name/object context.

These base slots are actual native `wrapper_descriptor` objects, with canonical
owner dictionary identities; binding creates actual `method-wrapper` objects
which trace both descriptor and receiver. They are distinct from container
`method_descriptor` and `builtin_function_or_method` values. Subclass receivers
are checked through actual type ancestry. Native direct invocation, read-only
name/qualname/doc/objclass/self fields and type identity are implemented.
Complete wrapper-slot reflection, method-wrapper representation/rich comparison/
hashing and general builtin slot metadata remain separate boundaries.

Instance and exception `__dict__` values are actual lazily materialized arena
dictionaries. Raw get/set/remove and direct dictionary mutation share the same
storage. Assigning an instance dictionary replaces it; deleting one replaces it
with fresh storage, leaving saved old dictionaries valid. Exception dictionaries
are assignable and aliased, but cannot be deleted. Dedicated args and
AttributeError name/obj slots remain separate from user dictionary keys. User
class dictionary descriptors/overrides take precedence. Exact object() has no
arbitrary instance dictionary; native layout allocation guards remain in force.

Conditional reentry is permitted. A shared safety guard rejects more than 32
active native attribute operations with explicit Unsupported, preventing native
stack exhaustion. This finite native resource boundary does not implement or
pretend to match Python's configurable recursion limit and RecursionError.
Explicit base operations on additional primitive/native layouts and complete
`__slots__` layouts/getset-descriptor reflection remain unfinished capabilities;
type construction explicitly rejects a slots declaration instead of silently
allocating a dictionary with the wrong layout.
Module PEP 562 lookup retains its separately implemented module behavior.

`tests/object_attributes_oracle.py` is an independent developer-only CPython
3.14 oracle. Its fixture and native example compare hooks, base bypass,
metaclasses, dictionary alias/replacement/deletion, exception native slots and
wrapper type identities. Additional tests cover subclass errors, saved wrapper
and old-dictionary cycles, collection, controlled reentry and safety recovery.
No oracle or interpreter is used by compiled native applications.
