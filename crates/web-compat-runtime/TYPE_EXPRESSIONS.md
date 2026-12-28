# Native type expressions

GenericAlias, Union and classmethod_descriptor are actual native layouts with
traced storage and canonical type identities. They are not ordinary instances
carrying approximate integer/string values. Their implementation executes Rust
native callbacks and object protocols, with no Python interpreter or eval.

GenericAlias retains its origin Value, exact args tuple, lazy parameters tuple
and unpacked flag. Its public constructor accepts non-type origins as CPython
does. Builtin list/dict/tuple/set/frozenset subscriptions use genuine canonical
classmethod descriptors; exact `type[int]` uses Python's separate special case.
No fake `type.__class_getitem__` attribute is installed. Alias calls delegate to
the actual origin and attach __orig_class__, ignoring only AttributeError and
TypeError as Python does. The iterator yields one unpacked alias and releases
the original immediately. Read-only metadata, comparisons, origin attribute
delegation and PEP 560 MRO entries are implemented.

Parameter collection preserves identity and declaration order, ignores bare
classes' __parameters__, follows nested list/tuple and __parameters__ protocols,
and caches only successful results. Custom typing substitution, scalar parameter
identity requiring boxed primitives, actual TypeVar/ParamSpec/TypeVarTuple and
PEP 695 binding machinery remain unfinished. The local type-expression recursion
limit is an explicit native capability limit, not a fabricated RecursionError.

Union has actual ordered args and lazy parameters tuples. Its canonical class
is named Union in module typing, matching Python 3.14's identity exposed through
types.UnionType. Nested unions flatten, duplicate members reduce and a singleton
returns its original value. Equality ignores argument order while repr and args
retain their first occurrence order. Binary type/alias unions and checked Union
subscription use their distinct acceptance rules, including None and string
ForwardRef conversion. Runtime isinstance checks preserve argument order and
short-circuit before unsupported parameterized aliases.

Hashing protocols are unfinished. GenericAlias, Union and ForwardRef dictionary
keys explicitly fail; they never silently use object identity instead of their
Python structural semantics. Union construction is restricted where arbitrary
custom hash/equality callbacks, unboxed NaN identity or unsupported native value
hashes could alter construction. Known pure metadata and supported mutable
unhashable values preserve Python's separate deduplication groups.

Native GenericAlias subclass layouts, weak references, reduction, full slot
descriptor reflection and arbitrary generic parameter substitution remain
explicit boundaries. The general empty-tuple cross-identity limitation also
applies; cached parameters retain identity within each alias.

## Native types module

The initializer exposes implemented canonical type names and genuine
resolve_bases/get_original_bases source ports. Constructor support is separate
from type identity: FunctionType/CodeType dynamic construction still rejects
until code objects retain actual native entry points and all required closure,
signature and globals semantics can be preserved.

CapsuleType, GetSetDescriptorType, MemberDescriptorType, SimpleNamespace,
DynamicClassAttribute, coroutine, new_class and prepare_class remain explicit
Unsupported names. They are not mapped to other superficially similar kinds.
The full Python 3.14 __all__ list is retained, so import-star cannot quietly
claim a complete module by omitting unfinished names. Project source and pinned
inventory provider precedence remain separate compiler graph responsibilities.

The behavioral reference is local developer CPython 3.14.8. Official references:
[GenericAlias](https://docs.python.org/3.14/library/stdtypes.html#types-genericalias),
[types](https://docs.python.org/3.14/library/types.html),
[CPython GenericAlias source](https://github.com/python/cpython/blob/v3.14.8/Objects/genericaliasobject.c),
[CPython Union source](https://github.com/python/cpython/blob/v3.14.8/Objects/unionobject.c).
Developer oracle scripts are never runtime dependencies.
