# Native clock and sleep adapter

The `time` core builtin exposes actual native `time`, `time_ns`, `monotonic`,
`monotonic_ns`, `perf_counter`, `perf_counter_ns` and `sleep` functions. Wall
timestamps come from the OS system clock. Monotonic/performance readings share
a process-local monotonic origin; their origin is intentionally unspecified.
Functions retain their actual module as `__self__`.

Sleep converts exact integers and native integer subtypes through their integer
payload. Other supported objects use `__index__`, not `__float__`. Native
blocking sleep runs on the calling owner thread. Negative/nonfinite/overflow
inputs and arity/keyword errors are checked before sleeping. Python signal
handlers, thread scheduling equivalence, formatting, clock mutation and
clock-info metadata remain separate gates.

`gmtime` and `localtime` use the operating system's C time ABI. The immutable
native `struct_time` stores nine sequence fields and two separately traced
named fields (`tm_zone` and `tm_gmtoff`). It supports tuple iteration, indexing,
slicing, comparison, count/index methods and structural dictionary keys.
Construction follows Python 3.14's strict dictionary-field validation, including
duplicate and unexpected field errors. It is a genuine tuple-derived native
type, with readonly attributes; it cannot be subclassed. Serializers, complete
member-descriptor reflection and replacement methods remain separate gates.

The calendar source case compares fixed timestamps, leap dates, constructor
fields, tuple methods, errors and real module receivers against CPython 3.14.8
in debug/optimized binaries after hiding the entry source and emptying PATH.
Evidence is in `target/compat-time-calendar-proof/final/evidence.json`. Its
Windows source epoch has not yet been validated in Linux. Platform time ranges
and local timezone names come from the actual OS. The native ABI follows
[CPython's time module](https://github.com/python/cpython/blob/v3.14.0/Modules/timemodule.c).

Runtime tests check OS wall-clock bounds, a common monotonic/performance origin,
actual module retention and callback collection/exception identity. The source
test compares CPython 3.14 output for clock types/order, a real short sleep,
integer/index conversion, module receivers and error cases in debug/optimized
native binaries, with the entry source hidden and PATH emptied. No original
`datetime` or Django startup success is inferred from these tests.

Original Django's full linked executable reached the unmodified
`datetime.py`/`_pydatetime.py` fallback and stopped on the missing `time` module
before this adapter was added. A subsequent full canonical `datetime` build
linked all 299 graph modules and executed the original fallback with empty
PATH; it advanced to `_pydatetime.py:712` and stopped on missing `divmod`.
That executable predates calendar conversion and is recorded separately in
`target/web-compat/original-datetime-native-build-next/native-execution.json`.
Neither checkpoint demonstrates complete Django or original datetime startup.
