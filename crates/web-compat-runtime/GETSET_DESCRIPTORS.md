# Native getset descriptors

`getset_descriptor` is an actual final builtin layout, distinct from property,
method descriptors, and slot member descriptors. Its canonical class is also
exported as `types.GetSetDescriptorType`. Each descriptor stores its owner
class, name, optional documentation, native getter/setter function pointers,
and a private cache for the first successful qualified-name lookup. Its only
object edge is the owner class; there is no runtime source evaluator or new
closure representation.

The Rust factory is
`Heap.getset_descriptor(owner, name, doc, getter, setter)`. Optional callbacks
use the existing native call ABI and receive an environment tuple containing
the checked receiver. Getter calls have no arguments. Setter calls receive
the assigned value; deletion calls the setter with no arguments. Assigning
`None` therefore differs from deleting. Callback returns from assignment are
ignored. Existing native call frames and roots preserve callback exceptions,
reentrant collection, receiver lifetime, and returned values.

Getset descriptors are always data descriptors, including readonly and
write-only descriptors. Lookup, assignment, and deletion respect inheritance
and precede instance dictionary storage. Receivers must be instances of the
descriptor's owner or a subtype. Public `__get__` accepts any owner value and
returns the descriptor for class access, while `__get__(None, None)` is invalid.
Receiver errors precede unreadable/readonly errors. Metadata and representation
follow the tested CPython contracts; the type cannot be directly constructed
or subclassed.

Every native dictionary view class now contains an actual `mapping` getset
descriptor in its real class dictionary. `type(view).mapping`, dictionary
lookup of that entry, explicit `__get__`, and ordinary `view.mapping` use the
same descriptor and native getter. The result is a fresh readonly proxy over
the view's actual dictionary, retaining that dictionary independently of the
view.

Validation uses [four runtime tests](tests/getset_descriptors.rs) covering
data precedence, inheritance, lazy metadata caching, setter/delete distinction,
callback GC, owner cycles, exact exception identity, and independent proxy
ownership. [Two original source projects](../compiler/tests/compat_getset_descriptors.rs)
compare reflection and errors with CPython 3.14.8. These and the existing three
dictionary-view projects pass native debug and optimized runs with hidden
original source directories and an empty PATH. The targeted runtime group
passes 19 tests. Evidence is recorded in
`target/compat-modules/getset-descriptor-evidence.json`.
The final complete runtime regression also passes 367 tests in 78 suites.

References are CPython's pinned [descriptor implementation](https://github.com/python/cpython/blob/v3.14.8/Objects/descrobject.c)
and the [type alias documentation](https://docs.python.org/3.14/library/types.html#types.GetSetDescriptorType).
The developer-only oracle is separate from native application execution.

This foundation does not retrofit every existing native attribute with a
getset descriptor. Metadata on the getset type itself is not yet represented
using the separate native member-descriptor layout. Pickling/reduce, complete
slot reflection, exact CPython reference-count timing, and complete original
FastAPI/Django application execution remain separate gates.
