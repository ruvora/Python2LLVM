# Native scalar string interning

`sys.intern` maintains a per-Heap table of actual scalar Unicode buffers.
Equal live interned strings share the same `Rc<str>`; existing aliases are
preserved. The table holds weak buffer references and explicit collection
prunes entries whose values have expired. It does not immortalize the buffer.
The string representation retains the existing UTF-8 scalar-value limitation.

The source differential verifies live identity, ordinary/Unicode/NUL strings,
module-bound builtin receivers and CPython 3.14 arity/type/keyword errors. The
native unit test verifies that dropping both live values expires the weak
entry and collection removes its key. Native source execution uses hidden
input source and an empty PATH in debug and optimized builds.

Native builtin functions installed by the `sys` initializer now retain the
actual module as `__self__`. Importlib's source-style functions keep their
existing function/globals representation.
