# Native itertools foundation

The core builtin `itertools` provides actual canonical native types `count`,
`repeat`, `chain`, `islice`, and `starmap`, including `chain.from_iterable`. Their objects
hold plain traced state and use the existing owner-thread heap. `iter(obj)` is
the same iterator; saved `count(1).__next__` is a real bound method-wrapper, as
used by the original pinned `threading.py`.

`count` supports native integer/boolean/float values and user numeric classes
with a real `__int__`, `__float__`, or `__index__` slot. Constructor validation
does not execute conversion or addition. Each next step invokes the native
arithmetic protocol, and a failed addition leaves the counter unchanged. Integer
unit-step fast-start normalization follows Python's bool/int distinction;
arbitrary precision integers do not wrap.

`repeat` preserves the original object's identity and retains it after finite
exhaustion. Finite counts use `__index__`, clamp negative counts to zero, and
provide a remaining length hint. Infinite length hints raise TypeError.

`chain` acquires each inner iterator lazily. `from_iterable` acquires its outer
iterator during construction. An inner next error can be retried; an outer next
or inner iterator-acquisition error terminates the chain. Exhausted iterators are
released before subsequent user callbacks. `islice` validates start, stop, then
step before acquiring the source iterator; consumes skipped positions; and clears
its source on exhaustion or iteration error. Index conversion errors are replaced
by Python's role-specific ValueError, without concealing internal native failures.

`starmap` acquires its source iterator during construction and calls the original
callable only when next is requested. Each consumed argument container uses the
same actual tuple conversion as CPython 3.14: exact tuples bypass user iteration,
while tuple subtypes and other iterable containers iterate once without a length
hint. The converted non-tuple container is released before the user function runs;
the actual call arguments remain rooted through callback-triggered collection.
Source errors and StopIteration preserve their original identity/value; function
and conversion failures consume the current argument item and allow subsequent
next calls to continue. The function and source iterator remain traced after
exhaustion. Since starmap has no extra mutable progress state, a callback can
reenter the same starmap iterator and consume another item normally.

User callbacks run after heap borrows are released. Short host scopes prevent
temporary pins from retaining exhausted iterators or discarded values across
later callbacks. Runtime tests cover callback-triggered collection, lazy timing,
error identity/retry state, original value aliases, captured bound-next lifetime,
and collection of unreachable repeat/container cycles. The source harness
compares CPython 3.14.8 and independent source-hash goldens with native debug
and optimized binaries, with hidden source and empty PATH. Completed runs are
reported separately from the runtime unit checks.

This is an initial foundation. The other 15 public exports, star imports/full
export inventory, native subtype allocation, serialization/copy state protocols,
and reentrant next on count/repeat/chain/islice have explicit unsupported diagnostics.
Recursive count/repeat representation is also an explicit boundary. No original
framework or entire stdlib compatibility claim follows from this module.
