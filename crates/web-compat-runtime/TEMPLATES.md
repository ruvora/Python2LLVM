# Native template values

`Heap::interpolation(value, expression, conversion, format_spec)` stores the
original native value, the parser's semantic expression text, the optional
`s`/`r`/`a` flag, and an already evaluated format-spec string. It does not call
`__str__`, `__repr__`, or `__format__`. The AOT compiler evaluates expressions
and nested format specifications in their source order before calling this API.

`Heap::template_literal(strings, interpolations)` requires `n + 1` strings for
`n` native Interpolation handles. `Heap::template(parts)` implements the public
constructor's adjacent-string merging and empty gaps. `template_concat` creates
a new native Template and retains the interpolation identities. No Python source
or bytecode is evaluated by these APIs.

Template, Interpolation, and TemplateIter have per-heap canonical native type
identities. Template's strings/interpolations are stable tuples; nonempty values
is a fresh tuple whose elements alias the original values. Empty interpolation
and values tuples share a Template-specific traced singleton. This does not
implement the general empty-tuple singleton: cross-identity with an unrelated
`Heap::tuple(vec![])` remains an existing runtime limitation.

Iteration returns nonempty literal strings and the actual Interpolation objects.
Properties are read-only, the types cannot be subclassed, equality is identity,
and native dictionary keys retain identity even when an interpolation's value
is an unhashable list. The generic Python `hash()` builtin and complete slot
descriptor introspection are separate runtime gates; no CPython hash number or
complete builtin-class protocol is claimed here. Attribute deletion remains
subject to the compiler/runtime's existing general deletion support.

`tests/templates.rs`, `examples/templates_corpus.rs`, and the independently run
CPython 3.14 oracle `tests/templates_oracle.py` cover constructors, errors,
metadata, identity, mutation rejection, deferred conversions, iteration,
concatenation, cyclic repr, reentrant collection, and collection of cycles.
They do not demonstrate a complete `string.templatelib` module import adapter,
an original FastAPI/Django application, or all PEP 750 AOT evaluation behavior.

Reference semantics: [Python template library](https://docs.python.org/3.14/library/string.templatelib.html),
[CPython 3.14.8 Template implementation](https://github.com/python/cpython/blob/v3.14.8/Objects/templateobject.c),
[CPython 3.14.8 Interpolation implementation](https://github.com/python/cpython/blob/v3.14.8/Objects/interpolationobject.c).
