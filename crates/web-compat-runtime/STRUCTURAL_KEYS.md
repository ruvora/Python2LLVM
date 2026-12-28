# Native tuple keys

Native dictionaries and sets accept tuples whose components use the supported
primitive numeric, string, bytes, safe identity, weak-reference and nested tuple
key rules. Equal tuples deduplicate structurally and retain the first original
key object. Boolean, integer and exactly equal float components share the
existing numeric equality rules. This extends canonical keys in the current
dictionary implementation; it does not introduce a public Python `hash()` API
or a new hash-table performance claim.

An original tuple key traces its actual children. Private canonical components
do not add a strong edge to a weak referent. Collection clears weak identities
recursively before invoking callbacks, so distinct references that were equal
while alive cease to equate after their target dies. The same dead reference
continues to identify its existing key.

Nested unhashable components raise the original outer tuple's dict-key or
set-element error, including the component's actual unhashable type. Custom
hash/equality, structural frozenset/code/bound-method/stat-result components,
NaN identity and tuple nesting beyond the finite native limit remain explicit
boundaries. Tuple subclasses are not established by these checks.

Validation includes [structural keys and GC](tests/tuple_keys.rs), the internal
callback tests in [weak_refs.rs](src/weak_refs.rs), and actual CPython/debug/
optimized native execution of the unchanged Django migration tuple/set
algorithm in [the source harness](../compiler/tests/compat_comprehension_callables.rs).
Framework imports and full application execution remain separate gates.
