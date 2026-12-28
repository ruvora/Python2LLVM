# Native dynamic ABI foundation

Later native extensions are documented separately: [pattern matching](PATTERNS.md),
[weak references](WEAK_REFERENCES.md), [structural tuple keys](STRUCTURAL_KEYS.md),
and [ABC caches and abstract methods](ABC.md). Native process flags are
documented in [SYS_FLAGS.md](SYS_FLAGS.md).
Clock/sleep and scalar string interning are described in
[NATIVE_TIME.md](NATIVE_TIME.md) and [SYS_INTERN.md](SYS_INTERN.md).

ABI version 1 is an owner-thread Rust value/call/arena interface. It does not
execute Python bytecode, import original frameworks, or implement the complete
Python object model. Existing strict/i64 compiler behavior is unaffected.

`Value` supports None, bool, arbitrary precision integers, f64, Unicode,
bytes, and `ObjectHandle`. Unicode is UTF-8 scalar text (`Rc<str>`), so Python
lone surrogate strings remain unsupported. Primitive `PartialEq` handles
numeric bool/int/finite integral float equality. Object values compare by
identity, not recursive container equality or user-defined `__eq__`.

The heap stores mixed lists, insertion-ordered mixed dictionaries, instance
attribute storage, immutable tuples, type/base metadata, modules and AOT native functions.
Container cloning is shallow: handles retain alias identity and shared
mutation. Dictionary keys coalesce native numeric equivalents and reject
list/dict keys. NaN-key identity and user-defined hashing/equality remain
unsupported. No user callbacks run while a dictionary or other heap borrow is
held. The initial dictionary uses a vector, not an optimized hash table.

Handles contain heap identity, slot, generation and owner thread. Reusing a
slot changes its generation. Stale, foreign-heap and wrong-thread access
returns distinct errors. `Heap` and `RootGuard` contain Rc/Weak and cannot be
sent or shared across threads in safe Rust. A copied handle used on another
thread is also rejected at runtime. There is no unsafe Send implementation.

## Roots and collection lifetime

Allocation outside a native frame returns an **unrooted** handle. Register it
with `Heap::root` before any collection, or insert it into an already rooted
object. A raw Rust local handle, a returned metadata snapshot, a list/dict
snapshot or an arbitrary host collection is not automatically a root outside
native frames. Inside an active frame, value-bearing reads (`get_attr`, list/
tuple/dict snapshots, metadata and MRO reads) also pin returned references.
Detaching a child from its old parent before reentrant collection therefore
does not invalidate the live native local.

`RootGuard` owns a registered root but only a weak reference to the heap.
`Heap::clone` shares the same arena. Dropping the last Heap owner releases the
arena even if guards remain; a guard's subsequent `get`/`set` reports
`HeapDropped`, and dropping it safely performs no heap access. Explicit
`release` is idempotent; reading a released guard reports `RootReleased`.

Mark/sweep follows roots and active native-frame temporaries into list/dict
keys and values, attributes, instance classes, type bases, and function
environment/default/annotation/wrapped edges. Unreachable self/mutual cycles
are swept; graph objects hold handles rather than strong Rc links to one
another. Root replacement and dropped guards make old graphs eligible for
the next explicit collection. Collection is owner-thread, stop-the-world and
explicit; no concurrent/incremental collector or automatic threshold is
implemented.

## Calls and temporaries

`NativeCode` is an AOT function pointer:

```text
fn(&mut Heap, Option<ObjectHandle>, BoundCall) -> RuntimeResult<Value>
```

`FunctionMetadata` carries name/qualname/module, signature, annotations and
wrapped handle. Signature binding supports positional-only, positional-or-
keyword and keyword-only parameters, defaults, varargs/varkw and distinct
duplicate/multiple/missing/unexpected/too-many errors. Positional-only names
may enter varkw without binding that parameter, following Python's rule.

`CallArgs` is a **post-expansion** sequence of already evaluated values.
Compiler syntax checking, `*`/`**` expansion and expansion-time exceptions are
outside this prototype. `RootedCallArgs::evaluate` offers ordered AOT native
evaluation thunks, protects every thunk environment and earlier result, and
keeps argument roots until the object is dropped. Binding follows evaluation;
the original keyword insertion order is retained.
The frontend must root the callee before evaluating arguments, or use
`Heap::call_evaluated`, which holds that callee root while argument thunks run.

`Heap::call` releases all RefCell borrows before entering native code. It roots
the callee, environment, arguments, metadata references and bound defaults.
New allocations made in an active frame are conservatively temporary roots,
so a callback can reenter collection before returning them. Results borrowed
from a nested RootGuard are additionally protected in the current outer frame.
The runtime promotes the returned Value to an independent RootGuard before
removing frame temporaries. Callers retain that returned guard or store its
value in another rooted graph. Error and panic unwinding release frame and
argument roots. No native user finalizer executes inside collection/borrows.

## Object protocol subset

Types now store a C3 linearization and selected metaclass, with inherited
attribute lookup and inconsistent/duplicate-base rejection. `get_attribute`
and `set_attribute` are protocol operations, distinct from the raw storage
helpers `get_attr`/`set_attr`. Data descriptor getters precede instance
attributes; non-data descriptors follow them. Native functions bind methods,
and explicit staticmethod/classmethod wrappers retain their callable/receiver
roots. User `__get__`/`__set__` run only after arena borrows are released.

`Heap::call` dispatches native functions, bound methods, type construction,
metaclass `__call__`, and instance class-level `__call__` (instance dictionary
shadowing does not replace that special slot). Native `__new__` may return an
unrelated value and skip initialization; custom-new-only construction can
consume arguments without a custom `__init__`.

`build_class(ClassSpec, body_function)` and `type_new` execute the supported
class-creation path: metaclass selection, `__prepare__`, native class body,
metaclass `__new__`, ordered `__set_name__`, inherited `__init_subclass__`, and
metaclass `__init__`. Namespace dictionaries preserve insertion order. Plain
native `__new__` is automatically wrapped as staticmethod, and
`__init_subclass__`/`__class_getitem__` as classmethod when type_new installs
the body. This is not arbitrary Python metaclass execution: prepared custom
mappings, `__classcell__`/zero-argument super, `__mro_entries__`, mutable
`__bases__`, custom attribute overrides/fallback/deletion and the complete
type/descriptor protocol remain unimplemented or explicitly rejected.

Native exception objects carry identity, a type-name/message, optional cause
and notes. `RuntimeError::Raised(handle)` registers a pending tracing root
before a native frame unwinds. The host acknowledges caught errors with
`clear_exception`; until then collection cannot invalidate the exception.
CPython 3.14 `__set_name__` failures retain the original exception and add a
context note; they are not wrapped in a new RuntimeError. This small exception
representation is not the complete Python hierarchy/traceback/context model.

`tests/cpython_oracle.py` compares ten finite observations with an independently
compiled native Rust protocol example: C3 order/conflict, descriptor precedence
and method binding, type/instance calls, class-hook order, metaclass call,
new-only/non-instance returns, and exception identity/notes. Run with the H00
CPython 3.14 venv and `--native-exe` pointing to the built protocol_corpus
example. Evidence is written to `target/web-compat/object-protocol.json`.

Arithmetic helpers now dispatch class/MRO special methods, including strict
subclass reflected priority, NotImplemented decline and identity-preserving
raised exceptions. Special lookup bypasses instance dictionaries and binds
descriptors outside every arena borrow. `invoke_special` distinguishes a missing
slot from an explicit None value. Truth uses exact-bool `__bool__`, then
`__len__`/`__index__`, with negative/overflow checks. The standalone
`NotImplemented` singleton raises TypeError in boolean contexts, matching 3.14.
`tests/slots_oracle.py` compares 29 observations with the actual CPython.

The lazy per-heap canonical type cache traces the object/type metaclass cycle
and a finite builtin exception hierarchy. `exception_of` constructs typed
exceptions with arguments, class identity, attributes, cause and notes.
`exception_matches`/`error_matches` use ancestry or structured native error
variants, never spelling tests. The older `exception(name, message, cause)`
fixture API remains explicitly unclassified; giving it the name StopIteration
cannot make an iterator swallow it. Exception `args` reads use a stable tuple
identity, and assigning an exact tuple preserves that alias. Other iterables
are consumed completely with strong temporary roots before committing, so an
iteration failure retains the previous args and the exact raised exception.
Cause/context setters validate exception-or-None values; assigning cause also
sets suppression, while context changes do not. Suppression requires an exact
bool. StopIteration.value is stored independently from args. User class
attributes and data descriptors take precedence over these builtin payload
operations. `tests/exception_payload_oracle.py` compares fourteen observations
with actual CPython mutation behavior. Exception class/layout mutation and
complete exception serialization remain unfinished; class mutation reports
Unsupported rather than fabricating values.

Source-instrumented AOT calls expose actual cached Code, Frame and Traceback
objects. Static code names remain independent of mutable function names;
current frame lines and traceback line snapshots are distinct. Internal native
callbacks without source metadata are omitted from the visible Python stack.
Materialized frames retain and trace their captured builtin namespace, so
`f_builtins` remains the same mapping after globals replace `__builtins__`.
Traceback propagation records each caller unwind, preserves bare re-raise
identity, and permits repeated appearances of the same caller and source line.
Clearing `__traceback__` does not silently restore the removed current frame.
`render_error` formats these real frames while the heap remains alive.

Optimized native frames return a fresh FrameLocalsProxy on each
`f_locals` read. Reads and writes share the frame's locals; keys, items, values,
iteration and copy return snapshots, ordered by static local names then extra
keys. Extra keys may be non-string hashable values. Fast locals cannot be
deleted through the proxy. Proxy/frame/self-reference cycles are traced and
collected after their final root is released. Module/class locals retain their
actual dict alias. Cell-backed optimized locals read and write shared lexical
cells, omit unbound cells, and retain separate extra keys. They cannot be
obtained through an API that promises an actual dict alias. Full lexical
closure AOT conformance is a separate integration gate. Python bytecode,
instruction-index APIs, tracing/profiling and line jumps
remain explicitly unsupported. `tests/frames_oracle.py` compares twenty native
observations with CPython 3.14; `tests/frames.rs` also checks GC and host-error
boundaries. These finite runtime APIs do not establish full framework support.

`enter_context` binds and roots `__exit__` before resolving/calling `__enter__`,
using type-level descriptor lookup. `complete_context` passes the actual
exception class, object and traceback under an active exception scope. Only an
exceptional outcome tests the exit result for suppression; normal return,
break and continue retain their original rooted flow. Exit/boolean failures
preserve exception identity and context. Internal capability failures execute
cleanup but cannot be swallowed by its result or a Python cleanup exception.
`tests/contexts_oracle.py` compares nine observations with actual CPython with
statements; native unit checks add missing-method diagnostics, GC, control-flow
and host capability boundaries. Async context managers remain unimplemented.

`get_iterator`/`iterator_next` provide a rooted AOT loop protocol. A yielded None
is `Some(root(None))`; only typed StopIteration ancestry becomes outer None.
`next_value` preserves the exact user exception and allows a user iterator to
resume after a previous StopIteration. Native list/tuple/string/bytes/dict and
legacy `__getitem__` sequence iterators are implemented; only a missing
`__iter__` permits the latter fallback. Dictionary insertion serials preserve
positions across deletion, distinguish value replacement from key changes and
keep size-change errors sticky. Exhausted native iterators release their source.
Concrete iterator class identities, callable/sentinel iter and async iteration
are separate pending gates.

`Heap::builtins` shares native fn-pointer functions and type identities across
modules. Supported function adapters currently include print, len, getattr,
setattr, isinstance, iter, next and __import__. Import statements consult the
current frame's captured builtin mapping rather than a global __import__ name.
They pass the original five arguments unchanged and allow arbitrary hook return
values. Module initializers can supply their explicit builtin snapshot.
The default hook supports positional/keyword binding, C-int/index levels,
absolute and relative package/name/path/spec resolution, package child and star
from-lists, absent-child suppression and dependency-failure propagation through
the registered native module engine. Typed PEP 562 AttributeError is treated as
missing; other exceptions retain identity. The builtin distinguishes omitted
globals from explicit None. `tests/import_hook_oracle.py` compares 26 observations
with actual CPython imports and source packages; compiler source-lowering tests
remain separate. Custom builtin mappings, import warnings, runtime meta-path
finders and complete builtin signatures/functions remain pending.
Builtin constructors support selected bool, decimal int, str,
bytes-copy, list, tuple, dict and type operations; unsupported conversion forms
are diagnosed. Builtin value layout subclassing is explicitly rejected.
Python class creation supplies canonical object/type defaults, while the
low-level `type_object` API keeps its explicitly supplied bases.

Function objects privately capture their builtin mapping at definition time,
trace it and install it in native call frames. Reassigning globals.__builtins__
does not redirect an existing function, while mutation of the captured mapping
is shared. New definitions capture the current globals mapping, or their current
frame mapping when it is absent. `load_global` searches globals before that frame
snapshot. `load_global_with_builtins` lets AOT module initializers retain their
own snapshot across module-body reassignment. Public NativeFunction literals
and their environment=globals ABI are unchanged. `tests/iteration_oracle.py`
compares 16 observations including dictionary mutation, resumable typed-stop
identity, class ancestry and captured-builtin mapping mutation.

Printing helpers support the initial AOT frontend;
list/tuple/dict printing preserves insertion order, nested string/bytes repr,
singleton tuple commas, repeated aliases and active-path recursive markers.
The formatter uses explicit traversal tasks rather than Rust stack recursion.
Unicode scalar repr uses a checked-in CPython 3.14/UCD 16.0.0 printable table;
`tests/generate_unicode_repr.py --check` verifies all code points against that
reference without modifying the table. The generator runs at development time;
native output has no Python dependency. `tests/repr_oracle.py` compares twenty
native observations, including a deterministic 4,328-scalar Unicode sample,
all 256 byte values, cycles and aliases, and records Python/UCD versions and
table/generator/source/binary hashes in `target/web-compat/container-repr.json`.
Complete numeric coercion, in-place slots and custom repr remain outside that
subset. Float spelling
uses the existing strict runtime exponent sign/padding algorithm; unary
negation preserves the sign of -0.0. Original Python frontend class lowering,
dynamic source execution, PEP 649/749 annotation evaluation, weakrefs/finalizers/
resurrection, cross-thread sync bridges, coroutine scheduling, extension object
roots and original FastAPI/Django execution remain separate, unfinished gates.
Native metadata is not a claim that inspect/typing works for original Python.
