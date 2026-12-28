# Actual native list subtype storage

Lists retain their mutable native payload. Exact lists preserve the existing
`Heap.list`, `list_items`, append, replace and item APIs. A subtype additionally
stores its actual class, optional instance dictionary and physical named-slot
values. Allocation never substitutes an ordinary `Instance` for a list. The
strict compiler's separate runtime is unchanged.

`list.__new__` allocates an empty native list of the requested subtype. The
actual initializer then runs with the original positional and keyword arguments,
including custom initializers. The canonical initializer clears existing items
before obtaining the source iterator. Extending from an arbitrary iterable
obtains its iterator before observing its length hint, appends values as they are
produced, and preserves partial mutations on failure. Extending a list from
itself duplicates its current items once, including when its class overrides
iteration. Initializing a list from itself empties it.

Ordinary subtype declarations provide instance dictionaries and weak references;
empty slots and named slots follow their physical inherited capabilities. Named
slots, dictionaries and item storage remain independent when items are resized
or cleared. Mutating the class's `__slots__` attribute cannot alter that storage.
Data descriptors, instance dictionaries, native slot descriptors and user
attribute hooks operate on the actual native object. GC traces item, class,
dictionary and named-slot edges, including cycles through those values.

Canonical native operations provide indexing, slicing, iteration, containment,
representation, comparisons, concatenation and repetition. Slices and ordinary
concatenation/repetition return exact lists. In-place operations preserve the
subtype identity and its dictionary/slots. Custom source overrides run through
the existing dynamic protocol; index callbacks finish before the live payload
is read. No heap borrow spans an iterator, descriptor or other user callback.

The existing first-class-slice boundary remains explicit for overridden slice
access/mutation. Recursive custom representation, recursive distinct-container
comparison, class reassignment and complete pickle/reflection support remain
separate capabilities. Lists remain unhashable. This phase does not claim that
all other mutable-container callback corner cases are complete.

The source corpus compares CPython 3.14.8 with native debug and optimized
executables while entry and imported source files are hidden and PATH is empty.
It includes the byte-exact original Django `Choice`, `Group` and `NonCapture`
class definitions from the pinned `django/utils/regex_helper.py`; the extraction
range and source hashes are stored in the companion fixture metadata. This is a
test of those original class definitions, rather than full Django module or
routing startup. The pinned Python 3.14 `functools.py` does not contain the older
`_HashedSeq` class, so that class is not used as source provenance.
