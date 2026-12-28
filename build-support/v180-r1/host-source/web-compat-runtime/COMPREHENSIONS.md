# Native inlined comprehension bindings

Synchronous comprehensions use `begin_comprehension` and its lexical RAII guard.
Only iteration-target cells are swapped. The source keeps its actual Python
frame, code object, globals, and source position; a nested callable captures the
fresh target cell rather than the restored outer binding.

Statically compiled suspended comprehensions use:

```rust,ignore
let state = heap.begin_resumable_comprehension(owner, targets)?;
heap.resumable_set_temp(owner, slot, state.get()?)?;
// Statically compiled loop/await blocks; no guard crosses suspension.
heap.end_resumable_comprehension(state_handle)?;
heap.resumable_clear_temp(owner, slot)?;
```

Preparation briefly uses the existing guard. Once an opaque, plain traced state
object is allocated and rooted, its scope record is removed atomically from the
global synchronous guard stack and the guard is disarmed. No `RootGuard`, Rust
closure, or source evaluator is stored in the heap. The state traces its owner,
actual frame, lexical storage, and saved outer cells. The owner's temporary is
the persistent root; abandoning the owner/state cycle does not leave a global
scope registration behind.

Ending a live state requires that owner's actual running source frame. Saved
cells and the current physical frame's locals/optimized flag are restored in
generated lexical LIFO order. The failure line is retained. A cleared state is
idempotent, including after its owner has completed. Independent owners use
independent lexical storage, and nested states restore the previous fresh target
cell before the original outer cell.

Runtime tests cover actual coroutine suspension, interleaved generators, nested
target shadowing, captured fresh cells, original cell/frame/code identity,
snapshot liveness under GC, invalid exits, idempotence, and collection of an
abandoned owner/state cycle. Compiler suspension lowering separately owns the
placement of enter/exit cleanup on return, exception, and explicit close. This
storage API does not add an automatic generator/coroutine finalizer or claim
arbitrary asynchronous Python syntax support.
