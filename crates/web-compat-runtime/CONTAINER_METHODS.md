# Native container methods and method descriptors

The existing arena list, dictionary and tuple objects now expose these methods:

| Type | Implemented methods |
| --- | --- |
| list | append, extend, insert, pop, remove, clear, copy, reverse, count, index |
| dict | get, setdefault, pop, popitem, clear, copy, update |
| tuple | count, index |

Each canonical builtin type stores actual `method_descriptor` objects. Thus
`list.append` and `list.__dict__['append']` are the same object, with the correct
descriptor type, owner class, name, qualified name and docstring. Native binding
produces `builtin_function_or_method` objects with an explicit traced `__self__`
and `__module__ = None`; private callback environments remain separate. Bound
methods hold the original container, never a snapshot. Unbound direct calls
validate the receiver before invoking the same native callback.

The reusable native descriptor API is `Heap.method_descriptor(owner, name, doc,
code)`, `bind_method_descriptor` and `native_method_receiver`. Callbacks receive
an internal environment tuple whose first item is the actual receiver. This
also permits primitive string receivers without boxing them as fake instances.
Descriptor binding and direct calls are implemented; inspecting wrapper-slot
objects through descriptor `__get__` / `__call__` remains explicitly unsupported.

List searches observe changes made by equality callbacks and retain the current
item while callbacks collect. `extend` commits each yielded item and preserves
partial mutation and the original iterator exception. Copies are shallow and
retain child identities. Dictionary update resolves `keys` once; absent keys
selects the iterable-of-pairs protocol, while method-body failures preserve their
identity. Malformed pairs retain earlier writes and suppress subsequent keyword
updates. Pop with no default raises a typed KeyError with the actual missing key;
an explicit default of None is distinct from omission. Popitem uses LIFO order.

Dictionary view objects are not replaced by lists: keys/items/values requests
remain explicit Unsupported until proper live views exist. List sort, additional
container methods, native container layout subclasses, wrapper-slot reflection,
general Python hashing/equality of dictionary keys, warning emission and the
runtime's scalar identity gaps remain separate implementation boundaries.

The independent CPython 3.14 oracle is `tests/container_methods_oracle.py`, with
its exact fixture in `tests/fixtures/container_methods_cpython314.json`. Native
tests also exercise receiver lifetime, mutation during equality, GC during
iteration, partial updates, one-time keys lookup and original exception identity.
