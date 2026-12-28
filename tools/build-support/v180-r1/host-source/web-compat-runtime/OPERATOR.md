# Native `_operator` foundation

The core builtin provider executes actual native functions over the same numeric,
comparison, descriptor, iteration and item protocols as compiled source. It does
not call CPython, interpret source or substitute framework objects.

Implemented exports are the 13 binary numeric operators and their in-place forms;
`index`, `abs`, `neg`, `pos`, `inv`, `invert`, `truth`, `not_`, `is_none`,
`is_not_none`; the six rich comparisons, `is_`, `is_not`; `getitem`, `setitem`,
`delitem`, `contains`, `countOf`, `indexOf`, `length_hint` and `call`. Ordinary
operator entrypoints reject keyword arguments. `call` forwards the target's
positional and keyword arguments without replaying it.

The canonical `builtins.abs` entry uses the same actual unary protocol, allowing
the unchanged standard library `operator.py` bootstrap import to resolve it.

`index` returns an unbounded normalized integer and invokes `__index__` once.
`length_hint` converts its default before observing the object, tries `__len__`
before `__length_hint__`, falls back only for protocol TypeError/NotImplemented,
and validates the returned integer and native ssize limit. Searches retain the
iterator and live operands across user callbacks and release per-item temporary
pins before the next callback.

`attrgetter`, `itemgetter`, `methodcaller`, `concat`, `iconcat` and
`_compare_digest` are explicit unsupported direct accesses. They are absent from
the public native namespace, so `from _operator import *` preserves the actual
Python definitions already supplied by the original `operator.py`. The native
provider does not install placeholder functions or delete those bindings.

Scalar numeric/bytes identity retains the existing unboxed-value capability
boundary. Searching for NaN against NaN is explicitly unsupported because the
ABI cannot distinguish same-object and distinct-object floats. Existing numeric
layout-subclass and warning-emission boundaries also apply.

`tests/native_operator.rs` checks native protocols, collection during callbacks,
hint errors and preservation of Python fallback bindings. The compiler fixture
and SHA-bound CPython 3.14 reference exercise actual AOT debug/optimized binaries
after hiding the source entry and clearing PATH. These checks establish the
finite module foundation; original FastAPI/Django startup and HTTP behavior
remain separate completion gates.

The second compiler corpus includes byte-exact CPython 3.14.8 `Lib/operator.py`
(SHA256 `eb4bd627ac1a6ecd480cdaa7521322095506dc0cbad4106e0a272a5195b04e10`).
Its source provenance is checked alongside the caller fixture, and the original
module file is hidden during native execution as well as the entrypoint.
