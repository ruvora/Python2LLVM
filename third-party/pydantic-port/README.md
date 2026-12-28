# Pydantic native ABI feasibility experiment

This directory records the interpreter-free **CoreSchema subset experiment**
and its integration into the native compatibility runtime.

The exact reference is pydantic-core **2.50.5**, downloaded by the H00 lock.
Its sdist SHA256 is
`1e740886083ff95530d694e6a3f09ed914bcf92a496d16acd307c6c3484fc36d`.
`SOURCE_ANALYSIS.json` records all 141 Rust source hashes and Python-bound API
observations. 135 files contain PyO3 tokens and 125 contain PyAny tokens;
these static counts do not measure port completion. `SchemaValidator` retains
Python objects and accepts/returns PyAny, and `SchemaSerializer` is likewise
Python-bound. Merely linking the existing `rlib` does not remove that boundary.

`web-compat-core` adapts the constrained integer checks' first-error ordering
from pinned `src/validators/int.rs`, and references typed-dict semantics. Its
source comments and `SOURCE_ANALYSIS.json` identify those uses. The upstream
MIT notice is preserved verbatim in `UPSTREAM-LICENSE`. All other glue is
implemented as a native value and schema adapter.

## Runtime integration

The native compiler resolves `pydantic_core._pydantic_core` when the source
inventory selects the pinned pydantic-core 2.50.5 distribution. The surrounding
Python package and its `core_schema` module use their inventoried source. The
native provider registers Python-compatible types, methods and exceptions inside
the pyrustc heap and links the Rust schema engine directly.

The provider implements the JSON-domain validation and serialization subset
below, numeric and boolean scalar coercion, structured `ValidationError`
details, JSON helpers, `Some`, `ArgsKwargs`, and `PydanticUndefined`. It
also provides schema-reference gathering, URL and multi-host URL parsing using
the pinned upstream URL crate, and `TzInfo` on the compiled Python datetime
class. Top-level string and plain serializer nodes call compiled functions
with the original input value and `SerializationInfo` when requested.
Rust tests call through the native module's Python-compatible interfaces
and exercise its heap references, ordered errors, Unicode, arbitrary-precision
integers and strictness overrides.

Native model plans construct the original class, reuse validated model
instances, and support nested model fields, single-name aliases, static
defaults, zero-argument factories, and extra-field policies. Validation
populates the model namespace and field set after the inputs validate.
Serialization reads the model fields and applies supported serialization
aliases. These plans share the primitive schema engine and retain actual
classes and factory functions in the runtime heap.

Model fields can call compiled no-info after validators and plain field
serializers. Validator failures preserve the original exception in the
Python error context. Scalar and model Decimal schemas resolve `Decimal`
from the compiled standard library module. The adapter calls that class's
constructor and comparison slots for supported bounds, and uses its string
conversion for JSON serialization.

Definition references resolve to compiled schema nodes. Per-call traversal
detects cyclic values while allowing shared objects in independent branches.
Dictionary plans validate keys and values and retain their error locations.
Smart unions rank successful branches by exactness and validated model field
counts. Left-to-right unions use the first successful branch.

Schema kinds, options and values outside the implemented runtime boundary
produce explicit errors. The standalone corpus uses its original strict
schema API. Remaining model work includes wrap and info-aware validators,
unsupported Decimal constraints, computed/private fields, alias paths and
choices, custom initializers, and the broader OpenAPI schema inventory.
Runtime tests verify the object adapter, model callbacks, and recursive core
schemas. Original package startup and end-to-end Decimal execution still
depend on the compiled stdlib bootstrap.

```powershell
pwsh -NoProfile -File scripts/cargo.ps1 test --locked -p pyrustc-web-compat-runtime --test pydantic_core
```

## ABI version 1

- The initial ABI is a public Rust crate API, **not a stable C ABI or the final
  pyrustc dynamic-object ABI**. `ABI_VERSION` is 1.
- `NativeSchema::compile(&serde_json::Value, NativeCallbacks)` takes an explicit
  schema snapshot. Unknown schema kinds/options and unbound callbacks fail
  schema compilation, rather than being silently dropped.
- `validate(&Value)` returns an owned JSON-domain value or owned errors with
  `type`, ordered `loc`, `msg`, `input` and optional `ctx`.
- `to_json(&validated)` serializes a previously validated result. The caller
  must not substitute an unrelated unvalidated value.
- JSON integers use `serde_json/arbitrary_precision` and `num-bigint`, retaining
  values beyond i64/u64 and avoiding f64 conversion. JSON object order uses
  `serde_json/preserve_order`. Python object identity, cycles, lone surrogates,
  arbitrary mappings and non-JSON objects remain outside this value boundary.
- `NativeCallbacks` owns named `Fn(Value) -> Result<Value, String>` callbacks
  with `Send + Sync + 'static` bounds. Arguments/results/errors are owned; the
  schema cannot retain a borrowed request value. The experiment registers
  native Rust `double_even` and `int_tag`, with independently written Python
  counterparts only in the oracle process. A failed after callback becomes a
  structured `value_error`. Callback cancellation/context/GC roots and foreign
  Python callbacks are not implemented.
- Callable fields cannot be JSON encoded directly. `corpus.json` is an
  explicit ABI projection: the original Python CoreSchema's known callable
  is replaced by `{"$native_callback":"symbol"}` at that field. This is not
  a claim that arbitrary serialized Python callables can be reconstructed.

The JSON-line test binary receives `{"schema":...,"input":...}` and emits
`ok`, `validation-error`, `unsupported-schema`, `serialization-error` or
`protocol-error`. An `ok` result contains the validated `value` and the raw
`serialized` JSON string. The binary imports/launches no Python; the separate
CPython driver creates the oracle and compares its output.

## Implemented experiment scope

Explicit strict int (multiple_of/le/lt/ge/gt), bool, Unicode string
(min/max character length), list, nullable, typed-dict (required/order/static
default/ignore-or-forbid-extra), no-info after callbacks, and no-info non-field
plain serialization callbacks. The serializer callback return-schema subset
is `str`; generalized serializer warning/fallback policies are not implemented.

`probe-web-native.py` compares **49 supported corpus cases** with the actual
installed `SchemaValidator`/`SchemaSerializer`, including complete supported
error objects and serialized strings. Another **7 cases** verify explicit
native rejection of unsupported lax/union/float/regex/alias/default-factory/
info-callback schemas. A successful negative rejection is not feature support.
The corpus is a finite feasibility check, not exhaustive Pydantic compatibility.

## Reproduction and remaining gates

Root owns workspace membership and Cargo.lock. With its lock prepared:

```powershell
$env:CARGO_TARGET_DIR = "$PWD/target/web-compat-core"
pwsh -NoProfile -File scripts/cargo.ps1 test --locked -p pyrustc-web-compat-core
pwsh -NoProfile -File scripts/cargo.ps1 build --locked -p pyrustc-web-compat-core
target/web-compat/venv/Scripts/python.exe scripts/probe-web-native.py --core-exe target/web-compat-core/debug/pyrustc-web-compat-core.exe
```

The result records native binary hash, PE import DLLs and differential cases.
The binary is run directly as a child process, never through CPython embedding.
No Python extension or PyO3 crate is a dependency of this native crate.

After root freezes the actual compiler, add
`--compiler target/debug/pyrustc.exe --compiler-frozen` to probe unchanged
original FastAPI and Django Python sources. Toolchain DLLs must be available
in PATH. The script hashes the original sources and preserves compiler
diagnostics. It never rewrites those apps to a custom SDK API; a successful
`check` still would not demonstrate a linked/running native framework server.

Model classes/metaclasses/reflection/PEP 649/749, Python value/exception/GC ABI,
arbitrary callbacks, recursive definitions, unions/generics, aliases, custom
core-schema generation, the remaining types/serialization/configuration,
original framework imports, a native ASGI listener and native-only deployment
remain separate gates. See the explicit blocked inventory in the analysis.
