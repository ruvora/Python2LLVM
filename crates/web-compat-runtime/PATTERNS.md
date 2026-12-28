# Native pattern matching

The compatibility compiler emits static Rust branches for value, singleton,
OR, capture, `as`, class, sequence, and mapping patterns. The subject is evaluated once. Literal
patterns use Python equality and truth protocols; `None`, `True`, and `False`
patterns use identity. Captures become actual lexical bindings before guards,
and remain bound when a guard returns false. OR alternatives short circuit.

Class patterns evaluate their class expression, test the instance, and extract
all requested attributes before matching nested patterns. Extraction honors
`__match_args__`, native builtin self patterns, metaclass `__instancecheck__`,
descriptor lookup, duplicate attributes, and `AttributeError` as a failed match.
Other errors retain their identity. Extracted objects remain rooted through
later descriptor callbacks and explicit collection; no heap borrow spans a
callback. Positional fields and keyword fields preserve their evaluation order.

The AST auxiliary `MatchCase` visitor is explicitly recursive in the compiler's
scope, definition, control, annotation, source-string, and suspension passes.
This keeps nested function captures, private names, conditional annotations,
and syntax diagnostics consistent with other compound statements.

Case bodies also use native continuation blocks for `yield`, `yield from`,
`await`, loops and protected cleanup. Selection evaluates the subject once in
a traced temporary slot, binds captures before the guard, and clears that slot
before entering a selected body or propagating a selection error. This keeps
the existing native-frame temporary-pin contract; clearing a slot alone does
not promise CPython reference-count reclamation timing within the same call.
Suspension in the subject or guard remains an explicit boundary. Structural
matching does not add a runtime AST evaluator.

Sequence and mapping eligibility uses actual per-type collection flags,
separate from user attributes and ordinary `__iter__`/`__getitem__` duck typing.
Native lists, tuples, and stat results are sequences; native dictionaries and
mapping proxies are mappings. C3 inheritance and actual `_abc` initialization
and virtual registration propagate the flags to existing and future subclasses.
Registration preserves CPython's stopping rules for immutable builtin classes
and already-equal branches. A raw user `__abc_tpflags__` attribute alone does
not register a class.

Sequence extraction preserves length checks, fixed unpacking, starred capture,
and wildcard behavior. A starred capture creates a real list. A starred
wildcard uses indexed access instead of draining an iterator. Empty patterns
and wildcard-only patterns avoid unnecessary callbacks. Strings, bytes, and
ordinary iterators do not become sequences merely because they are iterable.

Mapping extraction checks eligibility and length before evaluating key
expressions, calls the real `get(key, sentinel)` method, and keeps an actual
object sentinel. A duplicate evaluated key fails before that key's `get` call.
Rest dictionaries are copied only after value subpatterns succeed, and contain
the remaining keys in the source mapping's order. The ordinary native
dictionary key capability boundary still applies: arbitrary user-defined
hash/equality protocols remain explicitly unsupported. This phase does not
establish complete custom-key exception behavior.

Extracted sequence and mapping values remain rooted across callbacks and
explicit collection. Independent runtime tests verify that their helper roots
are released after extraction. These tests do not remove the native-frame
temporary-pin timing boundary described above.

Validation consists of CPython 3.14 source goldens executed against debug and
optimized native binaries with the original source hidden and an empty PATH:

- [value, OR, capture and guard scopes](../compiler/tests/fixtures/compat_formatting/match_values.py)
- [nested class extraction and errors](../compiler/tests/fixtures/compat_formatting/match_classes.py)
- [descriptor collection and release](tests/pattern_matching.rs)
- [case-body suspension, original dataclasses slot algorithm, errors and cleanup](../compiler/tests/compat_match_suspension.rs)
- [sequence, mapping, recursive ABC flags, errors, and syntax diagnostics](../compiler/tests/compat_collection_patterns.rs)
- [sequence and mapping callback GC/root release](tests/collection_patterns.rs)

The collection source corpus contains four projects, each compared with pinned
CPython 3.14.8 and debug/optimized native executables; a fifth test checks static
diagnostics. Existing value/class-pattern, closure, nested-class, and suspended
case-body regressions are recorded separately, without treating interrupted
test runs as completed suites. Evidence and file digests are listed in
`target/compat-modules/native-frontier-evidence.json`.

The collection fixtures use an explicitly user-defined `PatternMeta` forwarding
to the real native `_abc` core. They do not replace `abc` or another framework
module. An unmodified pinned `abc.py` is preserved with its
[source/license manifest](../compiler/tests/fixtures/compat_collection_patterns/ABC-SOURCE.json),
but its startup still reaches the explicit native `__slots__` layout gate.
Complete original `abc.py` initialization is therefore unproven. The source
corpus also exercises the mapping-pattern shape used by the original
`pdb._ensure_valid_message`; this does not establish full `pdb` execution.

These checks establish the specified language subset. Original framework
imports and application execution are separate verification gates.
