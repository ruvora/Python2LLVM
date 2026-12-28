# Native weak references

`Heap::weak_reference` creates a real `ReferenceType` object with a canonical
per-heap type identity. Repeated callback-free references to the same live
target reuse the reference. Calling it roots and returns a live target, or
returns `None` after collection. The raw handle includes its generation, so
reusing an arena slot cannot retarget an old reference.

Neither a weak-reference metadata snapshot nor a dictionary's normalized weak
key is a tracing edge to the target. Identity-key hashes are cached. A cached
hash survives target death; computing a first hash after death raises
`TypeError`. Supported live equality delegates to the target with roots held
through callbacks; dead references compare by reference identity. Custom and
structural target hashing remains an explicit boundary.

Trusted native callbacks support `_abc`'s actual weak sets. References with
callbacks are distinct from the canonical callback-free reference. Collection
first clears all dead targets and callback fields, then roots the entire
callback queue and invokes it outside the arena borrow. Callbacks for the same
target run in reverse registration order and can reenter collection. A
reference that is itself unreachable does not receive a callback.

Dictionary and set weak keys compare equal for the same live identity target.
After collection, only the same dead reference matches itself. The private key
representation never turns its cached target identity into a strong GC edge.
`_abc` callbacks use this to remove the actual stored key, including when the
caller supplies an equal callback-free reference.

This uses the heap's existing explicit tracing collection and native-frame
temporary-root contract. It does not establish CPython's reference-count
reclamation timing. Python-defined weakref callbacks, `sys.unraisablehook`,
proxies, weakref subclasses and the full Python `weakref` package are not yet
implemented. The public constructor rejects a supplied non-None callback.
Trusted internal callback errors propagate instead of being silently ignored.

Validation:

- [canonical identity, target death, generation reuse, hash and equality](tests/weak_refs.rs)
- Internal callback tests in [weak_refs.rs](src/weak_refs.rs) cover clear-before-call,
  ordering, nested collection, equal set keys and unreachable references.
- [ABC](ABC.md) compares the actual callback-bearing cache references with
  CPython through its separate source oracle.
