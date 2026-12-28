# Static Rust SDK example

`pyrustc-sdk-example` is a Rust implementation, linked into generated programs.
Its `pyrust_demo` Python interface is described by `pyrustc-sdk.json` and
`python/pyrust_demo.pyi`. The compiler checks these declarations against each
other before type checking the importing program.

Put a copy of the JSON manifest at the Python project's root as
`pyrustc-sdk.json`. Resolve its `crates[].manifest` and `modules[].stub` paths
relative to that file, or use absolute paths. The `.pyi` must belong to the
declared crate package. The compiler builds the crate with the pinned toolchain
and links its actual artifact; the generated executable needs neither Python
nor the Rust compiler to execute.

```python
from pyrust_demo import Buffer, hypot, retain_buffer, retained_buffer

buffer: Buffer = Buffer(2)
buffer.set(0, hypot(3.0, 4.0))
retain_buffer(buffer)
alias: Buffer = retained_buffer()
alias.set(1, 7.0)
print(buffer is alias, buffer.sum())  # True 12.0
```

The buffer owns an `Arc<Mutex<Vec<f64>>>`. Cloning shares its allocation, and
the retention API keeps that owner alive until `clear_retained()`. `values()`
returns a copy as a language list. Buffer locks are released before invoking
Python callbacks, so a callback can safely call methods on the original buffer.

Each function declares required parameter and return types, its Rust symbol,
whether it returns `PyResult`, and its thread contract. Inputs declare whether
the Rust API retains them. Callable inputs additionally declare `local` or
`thread` callbacks. `apply` and `map_buffer` accept local callbacks;
`apply_threaded` obtains a checked `ThreadCallable` adapter before invoking a
callback on another native thread. Exceptions propagate through `PyResult`.

Native types declare their Rust-owned shared representation, shared cloning,
and Send/Sync contract, and implement the runtime's display, truth, equality,
identity, graph, and transfer traits. `PyGraph::reaches` must report every
strong edge to language-managed mutable storage. It must be a pure tracer:
do not execute user callbacks, clone values with user behavior, or hold a
storage lock across another tracer. Native storage that can retain language
handles must check new edges before publishing a mutation. Declare
`MAY_REACH = false` only when no such edge can exist. Rust's own bounds also check native thread
operations. Dynamic exception payloads and mutable shared containers undergo
runtime transfer checks in addition to static type checks.

`PyTransfer::ALWAYS_TRANSFERABLE` defaults to `false`. Keep that default for
values whose actual contents, callbacks, module generations or future writes
need boundary checks. Mark it `true` only if every value and later state of
the declared Rust type is unconditionally transferable; enclosing containers
may then omit per-write validation for that type.

For custom keys, `PyKey::CANONICAL_HASH` defaults to `false` and the default
`hash_into` feeds the existing `key_hash()` result to the table's hasher.
Existing implementations of `key_eq` and `key_hash` therefore retain the legacy
prehashed path, including mixed unions. Opt in only by implementing a canonical
`hash_into` stream and setting `CANONICAL_HASH = true` for every value of that
type. Equal keys must feed identical representations, including equal numeric
union alternatives; preserve the `key_hash` compatibility contract as well.
Follow the exact pinned runtime's [key contract](../../crates/runtime/src/key.rs), rather
than treating its stream representation as a stable cross-version ABI.

The compiler may select `OwnedIntDict` or `OwnedIntSet` for a proven non-escaping
`int`-key place. Their internal table hash does not change `PyKey::key_hash`,
numeric-union equality, or the fallback used by extension keys. The generic
and shared representations keep their key contract. Likewise, nonnegative
list access and `List::locked_iter` are compiler-selected paths: the latter
requires a fresh scalar list, all associated writers joined, and a body without
callbacks or suspension. Ordinary mutable iteration keeps its existing path;
these helpers are not a replacement for the SDK's alias and lifetime checks.

`maximum_int` and `maximum_float` instantiate the same native Rust generic
`maximum<T: PyCompare>` with concrete types. They return one of their inputs,
so an existing NaN alias keeps its identity. A typed Python generic can also
accept and return `Buffer` without copying its owned allocation.

An SDK operation that creates a new `f64` result must pass it through
`pyrustc_runtime::fresh_float`. This assigns fresh NaN identity metadata while
keeping the numeric value a native `f64`. Passing through or returning an
existing float alias preserves its existing bits instead; buffer reads and
callback results follow that rule.

Schema version 1 supports fixed, required parameters and statically linked
crates built with the same pinned toolchain. Unsupported variadic/default stub
parameters and retained local callbacks produce diagnostics. Dynamic binary
loading and a stable cross-toolchain ABI require a separate interface.
The compiler validates a runtime source/rustc build identity and target marker
before linking. After changing runtime sources, rebuild the compiler and SDK
together; a stale archive is rejected with a rebuild diagnostic. Runtime trait
or error-layout changes also require this rebuild even when the `.pyi` function
signatures are unchanged. Use the compiler, runtime and SDK artifacts with the
same exact build identity and target.

`compiler/tests/sdk.rs` exercises native math, source-located errors, retained
handles, reentrant callbacks, callback errors, checked thread callbacks, queues,
function and method values, and module aliases without Python in the executable
process's PATH.
