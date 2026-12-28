# Concrete native iterator classes

The existing native byte, list, tuple, Unicode and sequence-fallback iterator
states expose canonical builtin class identities. They remain actual traced
iterator objects, rather than ordinary instances bearing a type label. The
runtime's separate mutable bytearray implementation uses the same class and
descriptor bridge for its real iterator state.

Each heap shares one class per iterator type. The class belongs to `builtins`,
inherits `object`, and provides real `__iter__`/`__next__` wrapper descriptors and
a native `__length_hint__` method descriptor. A bound wrapper retains its actual
iterator receiver. Direct class construction, ordinary instance allocation and
subclassing are rejected. Instance attributes and builtin class attributes are
immutable. Iterator types are available through their actual values rather than
being added as new public names to the builtin dictionary.

ASCII and other Unicode sources select `str_ascii_iterator` or `str_iterator`
when iteration starts. The selected identity survives exhaustion after the
source reference has been released. Unicode hints count characters, while the
existing iterator cursor advances through UTF-8 byte boundaries internally.
List and bytearray hints observe the current live native storage. A sequence
fallback with no length slot returns `NotImplemented`; exceptions from an
existing length callback propagate. Its cursor is read again after that callback
to preserve reentrant next calls.

This bridge preserves the existing native next/exhaustion rules and owner-thread
heap contract. Source references are traced while needed, and collection can
release a source once its iterator has reached terminal exhaustion. No arena
borrow is retained while a sequence callback runs.

The native `reversed` constructor first invokes a real class-level
`__reversed__` method, which may return any value; an explicit `None` disables
reversal. Lists use a real `list_reverseiterator` over physical live native
storage. Inherited list reversal bypasses other overridden length/item methods,
while an overriding `__reversed__` method takes precedence. Dictionary and view
reversal use the existing reverse dictionary iterator states. Generic sequence
fallback uses real length/item callbacks and the canonical `reversed` class.
An item callback failure clears that iterator's source, while preserving the
original non-termination exception. Reentrant reverse callbacks use the captured
pre-callback index, as CPython does.

Serialization, `__setstate__`, complete iterator reflection, allocation of
`reversed` subclasses, callable iterators and other absent iterator kinds remain
separate capabilities.
Existing dictionary, set, range, generic-alias, template, generator and lazy
builtin iterator classes retain their own implementations. This work clears a
specific `type(iter(b''))` gate in the original `_collections_abc.py`; it does not
by itself establish complete `collections` or framework startup.
