# FastAPI service compiler design for v1.1.0

This document records the a0 source audit and the implementation contract for
v1.1.0. The source audit used `main` at
`4b48daae721b797c8a0f69299b0afa3ec11ccbc0`. V180-r1, published as
v1.0.0, is the release baseline. The new compiler path described here is
planned work.

## Current service path and migration

The public CLI reads the project, chooses a service plan, runs role-specific
adapters, builds Native leaf objects, and links a service executable. Static
analysis and LLVM code generation already exist. The service-specific code around
those steps determines which applications can use them.

| Point audited | Current responsibility | v1.1.0 decision |
| --- | --- | --- |
| [cli.py](../../tools/packaging/cli.py) | Project and profile resolution, service dispatch, cache and publication | Keep the public contract. Both `check` and `build` will use the same service front end. Track sources, plan-relevant inputs, LLVM helpers and the linked host in cache eligibility. Preserve the previous executable on failure. |
| [service.py](../../tools/packaging/service.py) and [service_contract.py](../../tools/packaging/service_contract.py) | Select a composed app or an inventory factory, require inventory router aliases and a shared dependency, check role names, compare the composed shell and check route overlap | Isolate these checks for the legacy examples. The new path resolves declarations, actual symbols, module edges and router inclusion order. Remove legacy selection from the new path. |
| [Service adapters](../../tools/build-support/v180-r1/host-source/scripts/) | The stock adapter extracts inventory handlers. The order adapter extracts models and projection. Context, authorization, headers, streams, lookups and lifespan each have role-specific analysis and lowering. | Migrate the inventory adapter end to end. Convert the supported cross-app behavior into compiler rules. Keep the existing A7-A adapters for its full regression fixture until equivalent coverage exists. |
| [Guest compilation and link](../../tools/packaging/service.py) | Write `verified-leaf.py`, compile it, adapt the emitted LLVM text, combine companion objects and produce A7-A-specific unsupported-route entries | Emit the entry and helpers from verified compiler representations. Generate route data from declarations. Retain LLVM verification, compiler-owned support libraries, section collection and atomic publication. Eliminate the role adapters and LLVM text patching on the new path. |
| [Service bundle](../../tools/packaging/service_bundle.py) and [host build script](../../tools/build-support/v180-r1/build-v178-http-host.sh) | Package the legacy shell, scripts and two host archives. Select C entries and features when building those hosts. | Preserve the release snapshot. Package one prebuilt host for the new path. It must be linkable without rebuilding against application sources. |
| [A7-A host entry](../../crates/web-runtime/native-http/http_a5_a7a.c) and [integrated dispatch](../../crates/web-runtime/src/native_http_integrated.rs) | Register explicit role symbols, paths, prefix flags and Buffered/Timer/Stream modes. Invoke app-specific stream and lifetime hooks. | Generalize routing and lifecycle registration through compiler-emitted data. Reuse the transport and event-loop primitives. Keep app execution and state in the compiled guest. |
| [Order decoder](../../crates/web-runtime/src/native_http_order.rs) and [order adapter](../../tools/build-support/v180-r1/host-source/scripts/build-v178-http-a3-order.py) | Bind the approved order schema and adapt the order response | Generate application-independent binding and projection from schema information. Reuse compatible token, encoding and ownership primitives. |
| [Native project loader](../../crates/native/src/project.rs) | Resolve unconditional flat imports and preserve source provenance. It currently rejects packages and relative imports. | Reuse parsing, declaration identity and source mapping where applicable. Extend static resolution for project-local regular packages, explicitly resolved relative imports and package-qualified service entries. Resolve the project root explicitly. |
| [MIR verification](../../crates/native/src/mir/verify.rs), [HTTP coroutine lowering](../../crates/native/src/mir/http_host.rs) and [HTTP ABI](../../crates/web-runtime/native-http/pyr_http_v1.h) | Verify types, control flow and ownership. Lower the bounded HTTP await subset and define request-frame ownership across the transport boundary. | Keep these boundaries. Bring generated request control flow into VerifiedMir and test lifetime edges there. Add a versioned app descriptor if required, independently of the existing frame ABI. |

## Compile-time flow

```text
Python modules -> static symbol resolution -> Route Graph, Model Schema, Dependency Graph
    -> checked Service Plan -> HIR -> MIR -> VerifiedMir -> LLVM object
    -> linked Native ELF with the prebuilt HTTP host
```

The front end resolves framework APIs from import bindings, including aliases.
For example, a local function named `Depends` cannot become a FastAPI dependency
by spelling alone. The graph retains resolved module and symbol identities,
source spans, inclusion sites, and declaration and registration order. The
compiler reads the application without importing it or executing its factory
during a build. Python compiles each source AST to validate syntax and symbol
rules without running the code object. Static factory analysis uses lexical
bindings, including local imports and annotation-only declarations. A use of a
local binding before initialization is outside the supported declaration subset,
including when a Python version could defer evaluation of a type annotation.
Source-defined startup and factory effects execute in the compiled application,
subject to the supported initialization contract.

The Service Plan describes typed arguments, dependency calls, endpoint
invocation, response projection, error exits and resource cleanup. Its verifier
checks graph consistency, binding coverage, effects and the admissibility of the
request sequence. Lowering expresses the sequence and its failures in MIR.
VerifiedMir checks the resulting types, control flow, borrowing and ownership.
LLVM verification checks the emitted IR. There is no runtime plan interpreter.

## a1 development inspector

Run the inspector from the source checkout on the supported Linux build host.
The same Python entry point can be run directly during front-end development.

```bash
tools/packaging/pyrustc inspect --project benchmarks/fixtures/fastapi/a8a/pyrustc.toml --emit=routes
python -B tools/packaging/cli.py inspect --project examples/inventory-service/pyrustc.toml --emit=routes
```

The route array is in effective registration order. Each entry contains a
resolved endpoint, the declaration and inclusion locations, parameter and
dependency declarations, and the response model and status where specified.
An explicit `response_model=None` remains distinguishable from an omitted
response model. The inspector resolves static `Annotated` aliases before
recording binding metadata. A user symbol named like a framework API has its
own identity. The inspector accepts package-qualified entries under the project
root. For the flat service layout it also supports project-relative sibling
imports of the form `from .module import name`, with a diagnostic for mixing
absolute and project-relative imports of the same flat module.

Router inclusion is represented as a link while declarations are analyzed.
Each inclusion checks for cycles and validates the child's existing paths
against the explicit prefix at the call, even for routers outside the final
application. The parent's prefix does not repair an invalid empty child path
at that call.
Flattening observes later static additions to an included router, as in the
pinned FastAPI version. Matching tries the first full match in that order. If
there is no full match, the first method mismatch supplies 405 and its
`Allow` value. Slash redirects are considered after full and partial matches.
The graph lists OpenAPI, Swagger UI, Swagger OAuth redirect and ReDoc routes
separately as framework reservations when enabled by the app's literal
settings. They participate in matching before application routes, including
GET and HEAD, and expose the reservation without assigning a user endpoint.
They do not provide a Native implementation of the documentation response.
Matching also covers the root path, string and integer converters, and a
single decode of the HTTP request path. The API is a
development interface. The shipped installer and the legacy `check` and
`build` paths do not consume the new graph.

Successful inspection describes the initial application route declarations.
The Service Plan must reject dynamic registration from endpoint or dependency
code, including indirect framework effects that cannot be verified. The JSON
view carries display strings for types and defaults. For a2 and a3, pass
resolved declaration IDs, structured types, typed defaults, model schemas and
dependency call metadata to compiler stages. They should not parse the
inspector's display strings.

The [route-graph suite](../../benchmarks/fixtures/fastapi/check_route_graph.py)
checks the ordered graph, renamed modules and declarations, route additions
and removals, alias resolution, and located errors. CI runs the standard-library
unit suite. With the locked dependencies below, the suite also compares the
matcher with real CPython TCP requests and checks initialization and framework
reservations against the pinned FastAPI runtime.

```bash
python -B benchmarks/fixtures/fastapi/check_route_graph.py --external /path/to/fastapi-pydantic-demo --tcp
```

## a2-1 structured model schemas

The front end now has a [structured model schema](../../tools/packaging/model_schema.py)
in the same analysis result as the Route Graph. Model types reference the
resolved declaration symbol and its source location. Endpoint parameters,
return annotations and explicit response models also carry typed references.
The existing display strings are kept for inspection. A later binder or
projection can consume the typed references and field definitions directly.

Model declarations preserve field order, field and constraint locations, and
separate validation and serialization aliases. Required fields have no
default. An explicit null default is distinct from an absent default, and an
optional field can still be required. Literal list defaults are immutable
recipes in the schema. Their backing storage must be materialized for each
request that uses a default. The schema records which field types require
owned storage so later lowering can make transfers and cleanup explicit.

The initial model contract covers directly declared BaseModel classes, Native
`i64`, finite `f64` literals, bool, str, nested models, lists and nullable
types. It supports string aliases, `Field` exclusions, numeric bounds and
`multiple_of`, and string or list length constraints. `Annotated` can
contribute supported Field metadata, including a statically resolved name
bound to a Field declaration. The constraint retains its original declaration
location, including across imports. Unmodeled Annotated metadata receives a
source diagnostic. Model-level extra policies are
`ignore` and `forbid`. Dynamic factories and validators, regular-expression
constraints, unresolved forward types, and defaults that cannot be represented
without coercion receive a source diagnostic. Pydantic normally does not
validate defaults, so schema extraction preserves a supported default even
when its value does not satisfy a declared input constraint.

```bash
tools/packaging/pyrustc inspect --project benchmarks/fixtures/fastapi/a8a/pyrustc.toml --emit=schemas
python -B benchmarks/fixtures/fastapi/check_model_schema.py
python -B benchmarks/fixtures/fastapi/check_model_schema.py --reference --external /path/to/fastapi-pydantic-demo
```

The reference test compares schemas, field defaults, aliases and effective
constraints with pinned Pydantic, including a separate model with renamed and
reordered fields. Pull request CI runs this comparison against the pinned
A8-B revision, the Route Graph TCP comparison, and the a0 reference replay.
The schema is also the input to request binders and response projections.

## a2-2 HTTP parameter bindings

The front end builds a [typed HTTP parameter plan](../../tools/packaging/http_parameters.py)
from the effective route and its resolved parameter declarations. It infers
path captures and scalar query parameters and records explicit Path, Query,
Header and Cookie bindings. It leaves body, context and dependency arguments
for their corresponding compiler stages. Use the development inspector to
inspect each route's parameters, defaults and deferred arguments.

```bash
tools/packaging/pyrustc inspect --project benchmarks/fixtures/fastapi/a8a/pyrustc.toml --emit=bindings
python -B benchmarks/fixtures/fastapi/check_http_parameters.py
python -B benchmarks/fixtures/fastapi/check_http_parameters.py --reference --external /path/to/fastapi-pydantic-demo
```

The plan consumes decoded path captures, raw query bytes, and ordered HTTP
header bytes. It decodes query percent escapes once and distinguishes an
empty value from omission. Scalar queries take the last value, scalar
headers take the first, and supported query and header lists retain arrival
order. Header lookup is case-insensitive. The default Header naming convention
converts underscores to hyphens, and explicit aliases retain their spelling.
Cookies follow the pinned Starlette parsing and duplicate-key order.

The executable reference for the plan checks Native scalar conversion, typed
literal defaults, supported constraints, nullable parameters and scalar lists.
It records validation issues by source location, error code, input and
constraint context in path, query, header and cookie order. It withholds the
argument set when validation reports an issue. Signed integers use the Native
i64 domain and float values use finite binary64. An otherwise valid value
outside that domain has a distinct unsupported-input result. With explicit
`allow_inf_nan=False`, nonfinite float input has the FastAPI validation
error. HTTP float `multiple_of`, custom validators and dynamic defaults are
outside this binding contract.

The plan is a compiler input and inspection tool. Pull request CI runs both
the standard-library binding suite and the fixed FastAPI comparison,
including the A8-B path parameter.

## a2-3 JSON body binding

The [JSON body plan](../../tools/packaging/json_body.py) reuses the resolved
request parameters and Model Schema table. It records the body parameter
names, embedded keys and reachable model declarations. A single body model
binds at the root unless its Body metadata requests embedding. Multiple
body parameters use their effective aliases as object keys. The reference
returns typed records in model field order, with nested model identity and
typed lists. Successful binding decodes the request document once and passes
typed records onward without a JSON serialization round trip.

The supported profile follows pinned FastAPI's default strict Content-Type
handling. It recognizes `application/json` and `application/*+json`, including
media-type parameters. A nonempty body under other media types, or without
the header, remains raw UTF-8 bytes for validation. An empty body is missing
and an explicit JSON null is a separate value. Nondefault strict
Content-Type configuration is outside this profile. Syntax errors use the
reference's Unicode character offsets and take priority over HTTP parameter
errors. After successful parsing, HTTP parameter errors precede model
errors in the structured result.

Duplicate names are compared after decoding JSON escapes and retain the last
value. The schema distinguishes required fields, explicit null, literal
defaults and validation aliases. It validates nested records and scalar
lists in field and item order and applies `extra='ignore'` or
`extra='forbid'`. It preserves the V175 UTF-8 input envelope, including its
document, depth, decoded string and numeric-token limits. A UTF-8 BOM is
accepted. Other encodings, unpaired Unicode surrogates and nonfinite JSON
numbers are outside the declared Native profile even when CPython parses
them. Typed integer fields must fit i64. Explicit float `multiple_of` remains
outside the supported body subset.

```bash
python -B benchmarks/fixtures/fastapi/check_json_body.py
python -B benchmarks/fixtures/fastapi/check_json_body.py --reference --external /path/to/fastapi-pydantic-demo
```

Pull request CI compares the evaluator with pinned FastAPI on a separate
model and the original A7-B, A8-A and A8-B applications. It also builds the
existing [V175 scanner and binder](../../crates/native/src/backend/json_syntax_support.c).
The C checks cover the overlapping syntax profile and exact-type model
slots built from the schema. The FastAPI reference evaluator supplies the
additional coercion and error semantics. Generated Native binding code
remains an a4 deliverable.

## a2-4 validation error responses

Both binders produce [validation issues](../../tools/packaging/validation_errors.py)
with an error code, a typed location, the input before coercion and optional
context. The request binder collects them in pinned FastAPI order. JSON
syntax errors take precedence. For valid JSON, path, query, header and cookie
issues precede body errors. Model validation keeps declaration order,
list errors keep item order, and forbidden extras keep their input order.
The renderer consumes the sequence as supplied.

The reference response uses HTTP 422 and `application/json`. Each error
has `type`, `loc`, `msg` and `input` in that order, with `ctx` when present.
Messages come from the error code and its typed context, including decimal
display of finite float bounds and singular/plural length messages. The
response preserves JSON null, booleans, numeric values, strings and
containers before coercion. The decoded JSON value is used for `input` rather
than the request token's spelling. Raw UTF-8 bytes on a non-JSON body become
the same string that FastAPI reports. JSON is compact UTF-8, and
`Content-Length` counts bytes.

Offsets in JSON decode errors count Unicode characters. The reference
decoder supplies that position and the parse reason. When adapting the
V175 scanner, derive the character position from the validated UTF-8 prefix
instead of using the scanner's byte offset as the response location. The
test suite checks these two offsets against the same malformed document.

Malformed JSON encodings that FastAPI rejects with HTTP 400 stay on that
parse-error path. UTF-16 JSON that FastAPI can decode, nonfinite JSON numbers,
unpaired surrogates and other inputs outside the declared Native body profile
remain unsupported-input outcomes. A valid request proceeds to the endpoint.
User HTTPException responses and dependency execution errors belong to the
Service Plan and are separate from this renderer.

Pull request CI compares complete 422 payloads and response headers against
pinned FastAPI for combined binding errors and the original A7-B, A8-A and
A8-B cases. It also checks the message catalog against pinned Pydantic,
including numeric display boundaries. Native ELF HTTP error publication
remains part of the later lowering and integration work.

## a2-5 response projection

`inspect --emit=responses` exposes each route's response projection plan.
An explicit `response_model` supplies the schema. If the option is omitted,
the supported return annotation can supply it. Explicit `response_model=None`
disables response validation and uses the return edge's JSON shape. At each
edge the plan records a source location and the resolved shape, including
implicit null returns. Fixed-field object literals use named slots in source
order. For example, one edge can produce a model record and the next can
produce an object containing a string. The caller passes the edge and its
already-evaluated value to the projection.

Model schemas supply field order, validation keys, defaults, serialization
aliases and exclusions. The schema drives nested records, homogeneous lists
and string-keyed homogeneous mappings. An explicitly modeled response can
carry unresolved source slots where the endpoint's state types still need
to be resolved during lowering. The plan does not certify function effects
or mutations of a collection across calls. Native lowering must establish
that return values fit their slots. A supported list slice keeps its collection
shape. An item write invalidates aggregate shapes that may alias the mutated
container. Without an explicit schema, an unresolved return shape receives a
source diagnostic. With a schema, the unresolved shape remains a lowering
obligation.

The development evaluator validates the selected schema before producing any
success response. It writes JSON from the resulting slots without producing
an intermediate JSON document or executing the endpoint. It accounts for
the pinned Pydantic and Starlette float spellings, escapes Unicode strings
with UTF-8 output, and computes Content-Length in bytes. Schema rejection
produces the default non-debug HTTP 500 body. The default JSON response
for HTTP 204 has a zero-byte body and no Content-Length.

This plan covers default JSON response classes, static 200, 201 and 204
statuses, fields and types in the declared Native profile, and the literal
`response_model_by_alias` option. Response subclasses, custom serializers,
non-Optional response schema unions, arbitrary object introspection and
unresolved schemaless shapes require a separate contract. Out-of-domain
values such as nonfinite floats, integers outside i64 and unpaired Unicode
surrogates are distinct from response schema rejection.

Pull request CI compares exact ASGI status, headers and bytes for the three
original apps and source variations, including default 500 responses and
empty 204 bodies. The Python evaluator is a development reference.
Ownership obligations for these plans are defined below. Native code
generation and transport publication are verified in a4 and a5.

## a2-6 ownership and failure edges

`inspect --emit=ownership` exposes the checked development interface for a3
and a4. A boundary contains the existing HTTP, body and response plans, the
endpoint symbol, typed argument slots, dependency occurrences and return
edges. This is compiler data for inspection and lowering.

| Boundary | Obligation in the plan |
| --- | --- |
| Request input | The request and app state have externally owned scopes. Guest views can borrow the request spans and assembled body. The body assembler owns only successful read chunks. A failed read creates no new owner. |
| Nested construction | The shared construction flow covers argument slots, model fields and list elements. An initialized-field set or list prefix belongs to its parent. A child moves to the parent on commit success. On commit failure drop the uncommitted child, then the initialized part of its parent. A failed recursive child unwinds its own initialized portion before reporting failure to the parent. Optional null and inline scalars add no child owner. |
| Return edges | Lowering selects inline value, independent owner, borrow or an owned composite that contains borrowed fields. Borrows can depend on the bound arguments, the request view or the app-state lease. End each borrow and drop each dependent composite before releasing its roots. |
| Projection | Finish validation before preparing success. A projection may hold its own temporary values and borrow the endpoint result. Free it before releasing that result. The prepared output bytes have independent ownership. A 204 has an empty publication path without a body owner. |
| Errors | Request syntax and binding errors use their structured diagnostics. The body decoder distinguishes a parse failure from a JSON syntax issue. Response validation or output construction failure releases the success path's resources before starting a separate error encoder. If that encoder fails, unwind its resources and abort. |
| HTTP host ABI v1 | On `publish_head(OK)` the head is published, with header spans borrowed only for the call. `write_body(OK)` transfers the owned byte slot and clears the guest's obligation. `WAIT` retries with the same owner. A write error or cancellation releases the guest owner. After the transfer, finish failure or cancellation has no guest body to release. After head publication the plan has no route back to an error encoder. `finish_body(OK)` accepts end of body. |

Dependency markers carry declaration symbols and cache options for a3. The
binding operation summarizes argument preparation and successful acquisition.
a3 must expand it in the original dependency order, including the dependent
failure paths, cache ownership and state lifetimes. A diagnostic can own
scratch storage or borrow from still-live inputs. It cannot borrow an
argument that was unwound during partial initialization.

The ownership verifier checks every reachable edge. A use needs a live slot.
An owner with a live dependent borrow cannot be released or moved. Joins and
retries must agree on live obligations and publication phase. Terminal
edges discharge their local owners and end their views. Successful request
exits require the accepted phase from `finish_body(OK)`, including a 204 and
any error response whose transmission succeeds. Failed and cancelled exits
still unwind the live obligations. Invalid plan tests
exercise double release, missing cleanup, use after transfer, dead borrow
roots, wrong host outcomes and attempts to encode a replacement after
publication.

Return ownership modes describe the allowed contracts for an edge. a4 must
resolve the actual mode and roots from the verified endpoint, including the
effects of state mutation and suspension. Unknown source slots under an
explicit response schema are recorded as structural paths. A null path
component identifies an element of a list. A schema-less unknown shape or an
unsupported declaration is diagnosed at its source. An unresolved slot
cannot enter Native lowering until a4 proves its type and ownership.
Out-of-domain runtime values stay distinct from ordinary validation errors.

Neither the boundary data nor its verifier allocates Native resources.
Lowering must map these effects to the existing VerifiedMir ownership
checks, V175 owned bytes and the HTTP host ABI. Actual failure injection,
sanitizers, and Native resource cleanup remain a4 evidence. Socket delivery
and transport completion remain distinct from application body acceptance.

## a3-1 dependency graph

`inspect --emit=dependencies` shows the statically resolved callable
signatures and dependency occurrences for each application route. Each
signature retains its function symbol, Sync or Async mode, declared return
type and input sources. Input classification uses the including route's path
captures, so the same dependency parameter can bind from a path on one route
and from a query on another.

The route's inherited and decorator dependencies precede its signature
dependencies. The graph records children before their parent in the order
required by the FastAPI solver. A route-local path of child indices identifies
each occurrence by its place in the tree. Two references to one function keep
distinct paths, input destinations, source locations and `use_cache` flags.
The signatures share the function declaration symbol. A decorator dependency
has no argument destination.

This stage resolves project functions and diagnoses unresolved calls, cycles
and yield dependencies. It records the solver's traversal order. The fixed
FastAPI reference checks the effective
dependency trees of A7-B, A8-A and A8-B and observes a separate nested fixture
with repeated calls, router inclusions and source aliases.

## a3-2 request dependency cache

The dependency inspector lists a route's cache slots and maps each occurrence
to its slot. A slot carries callable identity and the declared return type
when available. For the supported ordinary function dependencies, the pinned
FastAPI key is the callable, an empty security scope list and an empty
computed scope. The compiler uses the resolved function symbol for the
callable. An import alias reuses that symbol and a same-named function from
another module receives its own slot. Security dependencies, explicit
dependency scopes, dynamic overrides and yield dependencies require separate
contracts.

Each request starts with empty slots. For every occurrence, resolve children
and bind the callable's own inputs before checking the slot. A valid cached
value is reused only when the occurrence has `use_cache=True`. A successful
callback fills an empty slot regardless of its `use_cache` flag. A bypass
with a populated slot uses the new result for that occurrence and preserves
the existing slot. A valid null result still initializes its slot.

Validation failures skip the affected callback and leave its slot unchanged.
Sibling occurrences are still visited and their validation issues are
aggregated in solver order. An exception from the callback aborts resolution
before that occurrence publishes a result. Only successful dependency
resolution exposes argument bindings to the endpoint.

The request owns the holder for each published slot. Injected occurrences
borrow the slot's value, with no independent obligation to release the slot.
A bypass result that goes to an argument has a separate temporary holder. A
discarded bypass result has no consumer. The request must end its dependent
borrows before cleaning initialized holders, including on validation failure,
exception or cancellation. Lowering must resolve whether each holder owns a
value or preserves a borrow from another owner. These obligations also apply
when a callback returns a value derived from one of its own dependencies.

The development evaluator uses caller-supplied binding and invocation hooks.
Pull request CI compares the cache keys, values, call order, validation
failures and exceptions with pinned FastAPI. Its request-isolation test
interleaves reference evaluator requests. Native storage, the final
ownership proof and execution under the HTTP host follow in later stages.

## a3-3 application and module state

`inspect --emit=state` exposes the selected app identity, state field
declarations, canonical storage symbols, initialization recipes and resolved
access sites. Import aliases and simple assignments of an existing storage
reference retain the same symbol. Separate calls to a factory create separate
app identities and factory storage. A module has one set of module-owned
slots in the same loaded module context. Request dependency caches have
request lifetime and cannot tear down either category of shared storage.

The front end records static initializers as it follows module imports and
factory calls. The state plan preserves that order for the selected roots.
It admits static Native literals, homogeneous lists and string-keyed
mappings, and statically resolved model constructors with named inputs.
Existing model schemas validate the initial records. Factory storage and
module-level app fields have app lifetime. The plan lists cleanup in reverse
initialization order and separates app shutdown from module-context shutdown.
Construction failure unwinds the initialized portion,
using a2's aggregate ownership rule for partially built values, and leaves
already initialized module storage under its existing owner.

State types come from static initialization, declarations, a resolved
dependency returning an alias, and supported typed item writes and list
appends. An empty container can carry an unresolved type obligation until the
source provides evidence. Such a slot blocks state materialization. A8-A's
empty card mapping is resolved from the provider's return annotation and
checked against the writes. Runtime requests supply values for the resolved
types. They do not determine the storage types.

The supported access forms include statically named app-state fields,
resolved module globals, dictionary reads, updates and deletes, and list
reads, iteration and append. The analysis diagnoses dynamic app-state keys,
incompatible item types, whole-slot rebinding, nested mutations it cannot
resolve, and ambiguous aliases that reach an access. Dictionary keys supplied
by a request are supported when their type is established. At lowering a
shared-state write must establish the new value's storage lifetime before
publishing it and release the retired value according to the verified ownership
contract.

Conditional results preserve an alias when both alternatives refer to the
same storage. Ambiguous shared aliases receive a source diagnostic. A return
annotation can refine the value type while preserving its storage or Request
and App provenance. The annotation alone cannot establish a framework
context. A local container can hold an existing shared member by reference.
Indirect access through an untracked composite and storage of borrowed
members into untracked containers receive source diagnostics.

The development evaluator materializes compiled initial state. Tests mount
that state in independent CPython instances of the original applications
and compare exact responses and sequential state transitions with reference
instances initialized from their original source. A separate
fixture exercises import aliases and two factory instances sharing only
module state. The tests also inject an initialization failure in the
development evaluator. Native stores and their lifetime proofs follow in
a4 and a5.

## a3-4 execution effects and concurrency

`inspect --emit=effects` combines the state plan and dependency cache with
per-function effect summaries. It retains the order of shared accesses and
resolved calls in branches and loops. A return or exception terminates
that path. Calling a synchronous helper inherits its effects at the call
site. Awaiting a directly resolved async helper inherits the suspensions in
its body, including those reached through other helpers. The reference fixtures use literal `asyncio.sleep(0)` as a checkpoint.
Native lowering currently admits the leading-checkpoint subset documented below.

On each possible path the analysis tracks observed storage. A subsequent
suspension prevents proving a shared update uninterrupted if it can use a
prior observation of that storage. The analysis conservatively includes
potentially aliased storage referenced by initialization recipes and does
not distinguish keys within one shared mapping. A branch that returns
before writing cannot carry an interruption into a sibling branch. Unknown
calls, unsupported awaitables and blocking calls leave located obligations.

The route plan considers dependency occurrences in solver order, including
child effects before a possible cache hit. The reference invocation checks
dependency and endpoint input issues before invoking the endpoint. A raised
dependency aborts the call chain. Await checkpoints record writes that may
already have committed. Cancellation unwinds the suspended call and request
resources, preserving already applied shared writes. The a2 ownership
contract supplies the request cleanup edges for lowering.

FastAPI-scheduled synchronous calls have worker-thread boundaries in the
reference effect model. A synchronous call is eligible for serialization
only within the proven subset, including that its observed storage cannot
be changed by another request. Potential worker-thread writers leave a
concurrency obligation on overlapping stores. A7-B's reservation can prove
an uninterrupted update under the single request executor. The analysis
records A8-A and A8-B's CRUD and list effects and retains the relevant sync
equivalence obligations for later verification.

Pull request CI drives three overlapping reservation requests, compares
dependency failure and exception paths, and observes cancellation before
and after a shared write using the pinned FastAPI exit stacks. These are
plan and reference checks. a4 must verify actual emitted calls, state
borrows across suspension, and cancellation edges in VerifiedMir.

### Service IR lowering (a4-1)

The development inspector emits a versioned compiler input from the Route
Graph, Model Schema, request and response boundary, and dependency, state and
effect analyses. It includes the decoded source snapshots used by declaration
analysis. The Native compiler reads this input through a developer-only command:

```bash
python3 -B tools/packaging/cli.py inspect --project project/pyrustc.toml \
  --emit=service-plan | pyrustc-native inspect-service
```

The Rust front end checks declaration references and imports structured service
HIR. It keeps route order, model field order, state initialization order and the
ordered uses of each request cache slot. Service control-flow lowering assigns
numeric block and callable IDs to the request and aggregate construction
plans. An endpoint block requires successful binding and cannot execute twice
along a path. The compiler retains ownership actions and runtime descriptors
for later lowering.

Adding `--leaf INDEX` to the Native command verifies a closed synchronous
scalar endpoint and a direct-call adapter over pre-bound arguments. The compiler
locates the original top-level AST declaration by symbol and source position,
lowers the body through existing HIR and MIR, and runs the existing verifier.
This proof covers the selected handler and adapter. Native HTTP binding,
dependency and state execution, response encoding, coroutine cleanup and
service object emission remain separate a4 steps.

### Native request binding (a4-2)

Service lowering compiles the HTTP and body descriptors into ordered argument
slots, with Native scalar, optional, list and record shapes. The binding
entry point takes decoded path captures and borrows the raw query, header and
body input. It checks JSON syntax before binding parameters, decodes the body
once, and consumes the resulting values without encoding an intermediate JSON
document. A validation failure returns ordered issues and discards the
partially initialized argument slots.

The Native compiler's development harness, `bind-service INDEX`, runs this
binder. It reads a service plan followed by a JSON array of request views, with
raw bytes represented as byte arrays in the harness protocol. The production
transport interface can pass those bytes as slices. The validation result
contains issue code, location, input and context. HTTP error presentation is
handled during response lowering.

`inspect-service --records INDEX` verifies model constructors in dependency
order. For a closed synchronous endpoint, the handoff lowers the original
function with its resolved parameter types and emits a verified adapter that
constructs nested records and calls the function once. The binding frame
supplies machine words and borrowed UTF-8 or scalar-list buffers to the exported
entry. Generated code builds shared Native lists and releases each initialized
list on either exit. VerifiedMir handles ownership inside the constructors and
the endpoint. A rejected bind returns before entering the exported function.

The handoff currently covers scalar arguments, strings, optional scalars or
strings, lists of int/bool/float, and nested required records. The leaf returns a
scalar. Mixed reference-list layouts, optional records, dependency state,
coroutines and HTTP publication have separate lowering boundaries.

On Linux the `service-proof` development feature builds and executes one
generated ELF module per fixture route and compares results with pinned
CPython, FastAPI and Pydantic. Test-only symbols count actual endpoint entry and
wrap allocations in the generated module, including its linked Native helpers.
The sweep tests each observed Native allocation point and checks that the
module retains no live allocations. The Rust binder's allocator is outside
that sweep. The probe's JSON envelope is only used to drive the tests.

### Native dependency and state lowering (a4-3)

The compiler lowers resolved dependency occurrences to direct calls and
typed locals. A fresh invocation owns its dependency results and its request
state. Children are scheduled before parents, including on a parent cache
hit. A bypass can initialize an empty slot. A later bypass keeps the first
cached value. Resolved declaration IDs distinguish same-name dependencies.

State recipes lower to dependency-ordered Native model layouts and separate
module and application factories. Generated code receives a borrowed handle
for each live scope. The Linux probe exercises two application instances
sharing one module and validates startup rollback and final release. The
original A7-B, A8-A and A8-B initialization plans are checked by VerifiedMir.

The executable checkpoint connects closed scalar-return handlers with
request-local dependencies and proven non-suspending shared state access.
Providers taking an unadorned string path parameter use the same decoded
capture supplied by route dispatch. Provider input validation beyond that
contract and structured response paths remain in progress.

Unresolved execution effects block the handoff. For example, the original
A8-A PUT checks for the card before replacing it. If DELETE runs between
that check and the replacement, the pinned FastAPI app can return PUT 200
and DELETE 204 with the replacement still present. Either whole-request
serial order yields a different observable result. This interleaving was
reproduced against the unmodified fixture with a line trace controlling the
worker's progress.

Native service projects default to `preserve`. An application can explicitly
choose the following project-wide contract:

```toml
[service]
concurrency = "sequential"
```

With this setting, handlers and dependencies accessing the same service
state execute on a common sequential request executor. The setting removes
the FastAPI sync worker boundary from the execution plan. Actual suspension,
unresolved effects and unproven storage remain subject to compiler checks.
The default requires proof of equivalence for sync access to shared mutable
state. A7-B continues to use the default and retains its concurrent
reservation contract.

A8-A and the pinned external A8-B source use separate project settings for
the sequential comparison. The A8-A overlap remains a regression against
the default policy. The Native handoff enforces a common gate for routes
using the same sequential state. Public `check` and `build` accept the policy
when the installation provides the prebuilt generalized host. An installation
with the legacy host reports a diagnostic for this setting. The policy is
also available in the effect and service-plan inspectors.

### Validation order and startup

The HTTP adapter classifies body preflight and endpoint argument validation
separately. A body syntax error exits before dependency resolution. An
endpoint validation error runs the generated dependency-only entry, including
provider path capture, the same occurrence order, cache behavior and shared
state handles as the successful entry. It skips endpoint argument
materialization and the handler. A dependency exception takes precedence
over the endpoint's 422 response. Provider input types outside the supported
dependency binding profile are rejected during lowering.

Declared module and application state factories run once before the listener
opens, including fields that are never read by a route. Model recipes are
checked against the Native type and field constraints during the build.
Constrained initializer values that cannot be proven from literals are
rejected with source locations. Exact declared defaults retain the supported
model's default semantics. Every initialized state owner participates in
startup rollback and shutdown.

### Native response bytes (a4-4 checkpoint)

The Native request binder emits structured issues. A common renderer encodes
the pinned FastAPI 400 and 422 responses from those issues, preserving error
and object order. Inputs outside the declared profile remain distinguishable
from normal request errors. The generated synchronous call probe also
projects scalar results directly into response bytes. It compares status,
content headers, and raw bodies with pinned FastAPI, including a 204 with no
body or content length.

The generated adapter projects bounded record results in response declaration
order, including nested scalar records, aliases, and omitted fields. The
encoder produces a 24-byte owned bytes value. A paired generated destructor
releases the owner with the allocator used by the generated module. The
probe checks the bytes of a 201 model response against pinned FastAPI and
injects allocation failures before and after the endpoint call. Fixed-field
dictionary returns with one proven shape lower to typed records, preserving
source expression order and projecting only the declared response fields.
Resolved HTTPException raises with a literal error status and string detail
preserve the status and detail across direct dependency calls. The A7-B
stock lookup and reservation and the A8-A summary, creation, duplicate, and
missing-card cases compare generated response bytes against the unmodified
apps. The reservation response writes its integer list through the Native
layout encoder. The reservation probe runs a sequence of calls against one
application frame. Pinned A8-B's greeting, record list, distinct model and
error-object responses, and creation compare as response bytes, including
finite float and string escaping cases. A fixed-object layout that provably
omits an unaliased required response field executes the handler once and
returns HTTP 500 without publishing the invalid model. Coercive response
validation remains outside this lowering.

The multi-route Linux probe links independently emitted route objects with
unique exports into one ELF. It checks that each stateful route agrees on
the shared storage layout, then uses one module and application frame for
the request sequence. The probes check creation, reads, updates, deletions,
reservation and inventory, and external product append across route
boundaries.

### Native checkpoint ownership (a4-5)

The generalized Native host admits leading `await asyncio.sleep(0)` statements
in an async endpoint without dependencies, a Request context or shared state
effects. The compiler matches the call site to the resolved imported symbol and
the checked suspension summary. The remaining body, its direct call, and its
Native materialization and cleanup edges go through VerifiedMir.

Rust owns the typed argument frame across these checkpoints. The host validates
the input before yielding, drops the request and temporary header views, and
acquires the Native call packet after the final resume. A disconnect releases
the suspended argument frame without calling the Native body. The host holds no
shared-state lock or borrowed Native pointer while the task is suspended.
Awaiting after Native local creation, introducing the checkpoint through a
dependency or helper, and awaiting a nonzero delay require separate lowering.
The legacy A7-A path keeps its existing coroutine behavior.

The transport unit test polls a checkpoint through an actual yield and then
closes the connection before resume. The standalone fixture compares two
checkpoints with pinned CPython and verifies that invalid input still produces
the original 422 response. The invalid placement test checks the source error
and preservation of the previous ELF.

### Native linking, deployment, and transport safety

Public `check` and `build` analyze the source and emit LLVM objects for the
verified routes and their callback table. The installed linker adds the one
prebuilt generalized HTTP host archive. The executable contains compiled
binding tables and route addresses. At startup it loads those tables, initializes
the shared state, and binds the common HTTP transport. The host takes
ownership of the generated response allocation and releases it after the
transport drops the final body reference.

The installed CLI tests exercise A8-A CRUD and redirects, A8-B lookup and
creation, and three concurrent A7-B reservations. The build trace checks calls
to application-build tools and file creation. The reference applications
build without generated Rust, Cargo, or rustc during application compilation.
The standalone Linux ELF needs glibc and its ordinary system libraries.

Native builds accept full-segment path parameters, including explicit
`str` and `int` converters. Integer captures match ASCII digits and
enter binding as checked i64 values. Out-of-domain integers get HTTP 400.
Mixed literal and parameter segments and unsupported converters are source
errors. Framework reservations share the ordered route table. A selected
documentation route returns 404 within the Native profile, so a user dynamic
route cannot receive a reserved GET or HEAD. Method mismatch and slash
redirect selection still include the reservations.

The safety check instruments generated service objects with AddressSanitizer,
compiles the Native C support with AddressSanitizer and UndefinedBehaviorSanitizer,
and runs the executable with LeakSanitizer enabled. Its TCP cases include
incomplete incoming requests, a reset after an append has committed, and
disconnects on the checkpoint route. A separate connection completes a request
before a slow reader drains the rest of a larger response.
The standalone C entry ignores SIGPIPE so a peer reset remains a connection-level event.
A separate test link fails the first generated allocation and checks for HTTP
500 followed by a successful retry on the same server.

Exact scalar model constructors in original endpoints and dependencies
resolve by declaration identity, including an imported or assigned alias.
The checked subset requires all fields to be supplied by keyword and
rejects constructors that need coercion, field constraints, or default
evaluation.

Request lists of strings use the existing Wide40 Native reference-list
layout at the exported call boundary. The verifier seeds the unknown
external element representation so internal optimization cannot select an
incompatible compact layout. The generated adapter owns the acquired
elements and drops partially prepared lists on failure.

### a5 integration qualification

The same installed CLI builds A7-B, A8-A, pinned A8-B and the independent
[parcel ledger fixture](../../benchmarks/fixtures/fastapi/a5_holdout/).
Service entries accept a local `package.module:object` through the public
`check` and `build` commands when the installation includes the generalized
host. The parcel ledger exercises relative imports, nested dependencies, an
application state map, nested input models, aliases, projected responses and
an integer path converter. Its second build changes a source route and a
validation alias; both changes are checked in the new ELF. During each
generalized build the process trace identifies the installed compiler's
`emit-service` call and the installed common host archive on the link line.
The audit permits LLVM version probes and checks that application builds
neither invoke external LLVM processing nor consume textual LLVM IR.

The [TCP integration check](../../benchmarks/fixtures/fastapi/check_service_integration.py)
starts a pinned CPython/FastAPI/Uvicorn server and the compiled ELF on separate
loopback ports. Both receive the same request bytes and Host header. The
comparison covers the status, raw body, Content-Type, Content-Length, Allow
and Location. The CPython server uses a whole-request gate for the explicitly
sequential A8 fixtures and parcel ledger. A7-B executes overlapping
reservations under the original concurrency contract. The integration
check verifies request cache isolation, committed state after a peer reset,
and final state through subsequent TCP requests. The a4 dependency-order
and checkpoint/error fixtures also run against actual CPython TCP servers.

The [offline deployment check](../../benchmarks/fixtures/fastapi/check_service_deployment.sh)
starts the resulting four ELFs and executes the Native CLI example in a
separate Debian 12 environment with an 8 MiB stack, loopback access, and
neither Python nor build tools. The existing A7-A and Hybrid paths continue
to use their own distribution and regression contracts.

## Supported contract for implementation

| Area | Contract | Compile-time exclusion |
| --- | --- | --- |
| App and modules | Module-level FastAPI instance or supported zero-argument factory. Static aliases and regular local packages, including proven relative imports. Static declarations and supported initialization run once in program order. | Dynamic imports and registration, cyclic or ambiguous imports, reflection, conditional registration with unresolved values. |
| Routes | GET, POST, PUT, PATCH and DELETE, static segments, full-segment path parameters with supported converters, multiple routers and literal prefixes. Preserve registration order, first full match, partial-match handling, slash redirects and one URL decode. Compare 404, 405 and the actual `Allow` value. | Unresolved patterns or converters, runtime route changes, custom route classes, sub-app mounts. Framework-provided documentation endpoints are outside the declared application route surface. Document that surface for each release fixture, including when FastAPI enables its documentation routes by default. |
| Bindings and models | Static Path, Query, Header, Cookie and JSON body bindings. Ordered BaseModel fields, nested models, supported lists, Optional, defaults, aliases, the supported `extra` policies and declarative Field constraints. Pin the dependency versions used for coercion and ordered error payloads, including `loc`, `type`, `msg`, `input` and `ctx` where present. | Multipart, arbitrary schemas or decorators, model mutation at runtime, dynamic default factories, custom validators whose behavior cannot be represented. Native integers have the existing i64 domain. Define the public boundary and verify it in a2 before enabling the corresponding binder. |
| Values and JSON responses | Statically known Native scalar and aggregate types, including finite f64 for the A8-B cases, owned models and lists, and statically inferable JSON return shapes. Support the fixture's distinct record and error-object returns, plus a model nested inside a JSON object. Apply response-model projection before publication and preserve explicit HTTPException status and detail. | Arbitrary runtime objects or unbounded return shapes, generic casts, arbitrary Response subclasses, and generalized Decimal, middleware and streaming features beyond the declared new-path scope. |
| Dependencies and state | Resolve nested `Depends` occurrences in their effective call order. Compute cache keys from the supported FastAPI semantics. A call with `use_cache=False` can fill an empty slot and must preserve an already cached value. Keep typed app and request state at their respective lifetimes. | Dynamic overrides, unproven effects, arbitrary yield-based scopes on the new path, runtime state keys and unsupported concurrent mutation. Legacy A7-A scope and lifespan behavior remains covered by its own regression. |
| Calls and suspension | Direct typed synchronous calls whose effects permit execution on the request executor. Lower leading `await asyncio.sleep(0)` with explicit resume and cancellation. Verify shared mutation does not suspend between checks and updates where the reference requires atomic behavior. | Blocking synchronous I/O, general asyncio, an implicit thread pool, arbitrary tasks and unsupported suspension patterns. |
| Hosting | Debian 12 Linux x86-64 and the released loopback deployment contract. The common host consumes ordered route data, HTTP frames and events. Runtime libraries come from the declared installation. | V181 external IPv4 binding, unrelated optimization work, or an implicit Native-to-Hybrid transition. |

Unsupported static constructs must identify the originating file, line and
column. They fail through the public source-error contract. A planned route is
eligible only when all of its relevant declarations, handlers and effects are
supported. The support matrix must distinguish user-declared routes from
framework-generated documentation routes.

### Transport and ownership

- Emit references to request callbacks and initialization hooks in immutable
  application data. The host receives the compiled table and schedules frames
  without named endpoint roles or per-application delay and stream switches.
- Keep the frame ownership contract in ABI v1. On `write_body(OK)` the host
  owns the buffer. On `WAIT` or error the caller retains it. Last-body
  acceptance and transport completion are distinct events. Request frame
  cancellation and release are each delivered at most once per live generation.
- A startup failure unwinds resources acquired before the failure. Each
  request edge releases initialized values and held resources according to the
  phase of the original request. Once a response head has been published, an
  error follows the transport and cleanup path for that publication.

## Validation applications

| App | Role and evidence |
| --- | --- |
| A7-A | Preserve the approved v1.0.0 order-service behavior and performance on the isolated legacy path. Use its generic-compatible operations as additional tests without requiring a full A7-A port for this release. |
| A7-B | Migrate the unchanged inventory app to the new path. Verify both routers, request-cache behavior, response projection, concurrent reservations and final stock. Exercise the expected 404, 409 and 422 paths. |
| A8-A | [New multi-module catalog fixture](../../benchmarks/fixtures/fastapi/a8a/). Tests a renamed factory, static and parameter routes, router prefixes, state through Depends, 201/204/404/405/409/422, nested models, alias and default handling, and removal of an internal response field. |
| A8-B | [External product catalog at the selected revision](https://github.com/Vishnu02071999/fastapi-pydantic-demo/tree/1dfcb3f7d00ec82366a73eb02bb7bc5e00a9049e), MIT, `main:app`. Compile the unmodified `main.py` and `models.py`. Test initial and final catalog order, insertion, mixed return shapes, float validation, path validation and slash redirects. The upstream missing-product response is HTTP 200 with an error object. Its original MIT notice must accompany any redistribution of its source. |

A8-B is a small demonstration application from another project. Its
on-disk source can be pinned and its service run without a database. In this
release only A8-A, A8-B, and A7-B are required to build through the new path.
No application-specific code may be used to make any of those builds pass.

The [reference transcript](../../benchmarks/fixtures/fastapi/oracle-linux.jsonl)
records 13 A8-A and 11 A8-B cases over loopback TCP. It was reproduced
byte-for-byte on Debian 12 Linux x86-64 using CPython 3.14.8, FastAPI
0.167.0, Pydantic 2.14.4, Pydantic Core 2.50.5, Starlette 1.10.0 and Uvicorn
0.56.0. The runner asserts status and case-specific behavior, including selected
headers and validation field order. The transcript also records complete JSON
error objects for later differential checks. This is a CPython reference, and
Native execution and performance remain release work.

To reproduce with Linux x86-64 CPython 3.14.8, obtain the external source at the
linked revision, then run from the repository root in a clean Python environment.

```bash
python -m pip install --require-hashes -r benchmarks/fixtures/fastapi/requirements-linux-amd64.txt
python -B benchmarks/fixtures/fastapi/oracle.py benchmarks/fixtures/fastapi/a8a /path/to/fastapi-pydantic-demo
```

## Implementation and approvals

| Stage | Acceptance evidence |
| --- | --- |
| a0 | Document app-specific gates and planned migration, define the support contract, and capture the A8 CPython reference with pinned source and dependencies. |
| a1 | Produce an inspectable Route Graph from original modules and source spans. Rename a factory, endpoint and module, then add and remove routes. Verify ordered registration, prefix joins, lookup and diagnostic cases against the reference before wiring production dispatch. |
| a2 | Generate binders and projections for unseen schemas. Verify absent, null, default and aliased fields, nested errors and ordered 422 output, partial initialization cleanup and no successful request round trip through an intermediate JSON document. |
| a3 | Record dependency occurrence order, cache hits and non-cached calls. Verify failure before endpoint invocation, request-state isolation and concurrent stock outcomes. |
| a4 | Lower the checked plan to VerifiedMir and LLVM from the common compiler. Verify one endpoint execution on the invoking edge, no execution on rejected requests, and exactly-once transfer and cleanup on normal, error, cancel and allocation-failure edges. Count zero app-generated Rust sources, external `rustc` and Cargo app calls, app-specific adapters, and post-emission LLVM text edits. |
| a5 | Link A7-B and both A8 applications with the identical prebuilt host archive. Exercise CPython differential checks over TCP, including raw status and relevant headers, complete validation objects and final application state. Verify the unchanged A7-A path. Add a held-out source variation after implementation. |
| r1 | Run affected safety, semantic, packaging and performance gates. Build via the public CLI offline and run the ELF in the declared Linux environment without CPython. |

Release requires independent evidence for declaration analysis, schema binding
and projection, dependency state, direct VerifiedMir-to-LLVM code generation,
the shared host, the two A8 app builds, TCP and state equivalence, ownership
safety, performance, and offline deployment. Compare equivalent Rust services
using the existing 95% confidence interval rules. The CPU-efficiency and valid
throughput lower bounds must reach 90%. The maximum RSS and p95 upper bounds
must stay within 120%. Against v1.0.0, retain upper bounds of 105% for CPU time
and 110% for maximum RSS. Compare workloads under matched connection and
arrival conditions and record startup and drained RSS separately. Reuse earlier
evidence as `EQUIVALENT` only for unchanged executables, transitive runtime and
measurement conditions. Final performance runs occur during r1.

For a2, preserve statically known response alternatives at each return edge and
generate their JSON projections without introducing a general heterogeneous
dictionary. For a3, verify the separate initialization and mutation boundaries
of A8-A's app state and A8-B's module globals. Limit serialized sync execution
to cases where its observable concurrency behavior is equivalent. For a5,
record raw response bodies and relevant header bytes in addition to normalized
JSON. In particular check the zero-byte 204 body, the full 307 Location header,
and JSON field order and encoding under the agreed reference settings.
