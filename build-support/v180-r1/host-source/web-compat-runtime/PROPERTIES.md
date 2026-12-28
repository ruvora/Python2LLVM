# Native property descriptors

`Heap::property(fget, fset, fdel, doc)` creates an actual `ObjectKind::Property`.
The canonical `builtins.property` constructor, class/instance descriptor reads,
setter calls and deletion use this object. `Heap::property_set` accepts
`Some(Value::None)` for a Python assignment of None and Rust `None` for deletion.
Setter/deleter results are discarded; callback exceptions retain their identity.

Properties override an instance's raw storage as data descriptors. Class access
returns the descriptor. Type creation runs `__set_name__` after installing class
attributes, and getter/setter/deleter decorators create new descriptors retaining
the original function references and explicit property name. Passing None to
these copy methods retains the existing accessor, as CPython 3.14 does.

fget/fset/fdel are read-only. `__doc__` and `__name__` are mutable and deletable;
an unset name follows the getter's current name. Copies preserve the distinction
between explicit docs and docs inferred from the getter. Abstract status is
computed dynamically from getter, setter and deleter flags in that order,
stopping on the first true flag. This does not implement ABCMeta enforcement.

All accessor/doc/name references are GC edges. Native callbacks run outside heap
borrows, with arguments and metadata rooted. AttributeError name/obj are native
nullable slots: unset differs from an explicitly assigned None, class attributes
and user descriptors retain precedence, and attribute-syntax getter failures gain
context while direct `property.__get__` failures retain their original fields.

`getter`, `setter`, `deleter` and descriptor methods work in bound and unbound
forms. Their complete CPython method-descriptor type/introspection layout,
explicit `property.__new__`/reinitialization, and property-layout subclasses are
not implemented. These known allocation/layout boundaries fail explicitly.
Auto-doc inference from primitive getter values also remains explicit Unsupported;
noncallable getters with an explicit doc are accepted and fail when called.
The generic Python hash builtin remains a separate runtime gate; property values
retain identity equality and native dictionary-key identity.

`delete_attribute` supplies runtime descriptor deletion plus supported raw
instance/class/module/exception storage deletion. Compiler lowering of every
Python deletion syntax is a separate gate. Existing typed-runtime properties
are unchanged.

Validation uses `tests/property.rs`, `examples/property_corpus.rs` and the
independent CPython 3.14.8 `tests/property_oracle.py`, including reentrant GC,
copy-name rooting, dynamic abstract flags, errors and accessor call order.
Reference: [CPython property implementation](https://github.com/python/cpython/blob/v3.14.8/Objects/descrobject.c).
