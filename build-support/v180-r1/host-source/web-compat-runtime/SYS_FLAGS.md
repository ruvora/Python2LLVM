# Native process flags

`sys.flags` is an immutable native tuple-derived object with 18 sequence
entries and 21 named fields. It has its own canonical `sys.flags` type and
traced storage. Iteration, indexing/slicing, sequence comparisons, structural
dictionary keys, representation and read-only fields use the actual payload.
Construction and subclassing raise the CPython 3.14 error forms.

Values describe the native runtime, rather than copying the Python process
which compiled or tested it:

| Fields | Native value and reason |
| --- | --- |
| `dont_write_bytecode`, `no_user_site`, `no_site`, `ignore_environment` | 1; no Python bytecode cache, site initialization or Python environment option parser runs |
| `utf8_mode`, `safe_path` | 1 / True; native strings are UTF-8 scalar values and source discovery uses the frozen graph |
| `optimize` | 0; Rust `-O` preserves Python assertions and docstrings |
| `hash_randomization`, `int_max_str_digits` | 0; the current canonical dictionary storage is a vector and integer conversion has no digit limit |
| `gil`, `thread_inherit_context`, `context_aware_warnings` | 0; there is no CPython GIL, spawned Python threads are still a separate gate, and warning context inheritance is not enabled |
| Other fields | 0 / False; no corresponding Python interpreter mode is enabled |

`sys.warnoptions` starts as a real empty mutable list. Application command-line
arguments are not interpreted as CPython `-W` switches.

Member-descriptor reflection, tuple method descriptors and struct-sequence
reduction/replacement remain separate unsupported boundaries. This object does
not imply that the original `warnings` module or original frameworks initialize
successfully.

The native runtime test checks policy, tuple equality/key behavior, read-only
storage and collection. The source differential checks shape, named/indexed
agreement, iteration, representation shape, constructor/subclass errors and
read-only errors against CPython 3.14, then executes debug/optimized binaries
with hidden input source and an empty PATH. It deliberately does not assert
that native policy values equal CPython's command-line flags.
