# Native annotation foundations

This is a finite native port of Python 3.14.8 annotation behavior. It is not
complete annotationlib, enum, typing, or Python compatibility. The application
never invokes CPython, libpython, eval, bytecode, or a source interpreter.
Developer oracles execute CPython separately and are not runtime dependencies.

## Implemented and measured

`Format` contains actual boxed IntEnum members, not ordinary instances or raw
integer substitutes. Their class MRO is Format, IntEnum, int, ReprEnum, Enum,
object; EnumType is the actual metaclass. Integer storage stays immutable when
the ordinary member dictionary's `_value_` metadata changes. Canonical integer
slot descriptors provide numeric operations, comparisons, str/repr, formatting,
index conversion and int conversion. Dictionary and set numeric aliases retain
the originally inserted key object while using a separate canonical key.

The explicit closed-enum host factory supports canonical aliases. Arbitrary
Python Enum declarations, EnumType iteration, enum.property reflection and full
enum construction machinery remain unfinished. Custom enum equality or hashing
is rejected at dictionary/set key boundaries rather than silently replaced.

`ForwardRef` has an actual native layout, class identity and traced owner,
globals, cells and extra-name dictionaries. Name evaluation observes explicit
locals, globals, module cache and owner namespaces, canonical builtins and live
cells in CPython order. It does not cache evaluated values. Missing names retain
typed NameError identity and `.name`; FORWARDREF may return the same unresolved
reference. STRING resolution cache and mutable argument/module/flag slots are
separate from evaluated values.

Private annotation execution contexts clone actual AOT native functions with
real globals dictionaries, captured builtins, native Code identity, defaults
aliases and real/fake closure cells. Literal source functions capture their
creation context; preexisting callees do not inherit the caller's fake context.
Frames, generators and coroutines trace and restore captured contexts. The fake
globals storage is an actual dict subtype: subscription invokes `__missing__`,
whereas raw globals access and `dict.get` preserve their distinct semantics.
Missing symbolic names are not inserted into that dictionary.

Context tracking converts every registered name stringifier in place to an
actual ForwardRef, preserving identity and original live cells/globals. The
result no longer traces the temporary context; cycles remain collectible.

The native annotationlib initializer exposes Format, ForwardRef,
call_annotate_function, call_evaluate_function, get_annotations,
get_annotate_from_class_namespace, annotations_to_string and type_repr. Supported
paths preserve direct user annotate calls, actual Format arguments, internal
format rejection, NotImplementedError fallback, exception ordering, separate
STRING probe, fresh result dictionaries, and managed class annotations. A native
Unsupported boundary is never swallowed as a Python Exception to manufacture a
successful fallback.

## Explicit unfinished behavior

Compound stringifier operators and callbacks,
arbitrary runtime-created ForwardRef expressions, ForwardRef structural hashing,
Python code-object compilation, Template-to-AST string rendering and string
`eval_str` evaluation remain Unsupported. Public constructor name recognition is
currently ASCII; compiled name stringifiers retain validated Unicode names.
ForwardRef's complete slot descriptors/weakrefs/reduction/subclass reflection,
all internal slot mutations, and complete _StringifierDict Python attributes and
methods are also unfinished. The native private dict subtype is not a claim that
all arbitrary dict subclass layouts are implemented.

GenericAlias and Union now have separate actual native layouts, constructors,
subscription and metadata support; their remaining typing, substitution, hashing
and reflection boundaries are documented in [TYPE_EXPRESSIONS.md](TYPE_EXPRESSIONS.md).

## Import and verification boundaries

The compat graph chooses an actual native annotationlib initializer only when
the selected provider is missing or a verified CPython 3.14.8 stdlib inventory
record. Project source retains priority; pinned source hashes are checked before
adaptation. This does not insert fake framework packages or report the original
FastAPI/Django acceptance gates as complete.

Independent CPython fixtures cover 13 enum groups, 17 ForwardRef groups and 11
annotation helper groups. Runtime tests additionally exercise live origins,
strong and cyclic GC, original dictionary keys, custom hash/equality boundaries,
callback collection and in-place reference conversion. Native standalone corpus
executables can run with PATH empty; the Python oracle runs only as a separate
developer comparison step.
