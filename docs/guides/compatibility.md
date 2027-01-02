# Compatibility

The current product baseline is v1.4.0 on **Debian 12 Linux x86-64**. The `native` and `hybrid` build profiles are explicit choices in `pyrustc.toml`.

| Area | Verified scope |
| --- | --- |
| Native CLI | Supported typed Python operations, functions, and module layouts compiled to ELF. Signed integers use `i64` storage. |
| Native HTTP | The generalized Native service path is described below. The approved order example uses the legacy path with its existing middleware, streaming, and cancellation contracts. |
| Hybrid CLI | Selected compatibility workloads. The original `filetype` 1.2.0 console entry point is a verified example. |
| Deployment | Native executables run on the validated Linux target with the required system libraries. |

The [order](../../examples/order-service/) and [inventory](../../examples/inventory-service/) examples show the supported FastAPI app shapes. Eligibility depends on their declarations, models, calls, and effects. Arbitrary app structures and general CPython C-extension interoperability are outside the verified scope. [FastAPI execution design](../design/fastapi.md)

Both Native launchers serve HTTP/1.1 and default to IPv4 loopback. The `--listen IPV4:PORT` option can bind an assigned IPv4 address or all IPv4 interfaces. IPv6, built-in TLS termination, and HTTP/2 are outside the verified deployment scope. [HTTP transport](../design/http-transport.md)

Use `pyrustc check --project pyrustc.toml` before building. Exit code `1` reports source or profile support issues, `2` reports command or project configuration errors, and `3` reports build environment or tool errors. [Diagnostics and rollback](getting-started.md#cache-diagnostics-and-rollback)

<a id="v110-release-candidate"></a>

## Generalized Native services

The installers include the HTTP, asynchronous I/O, and PostgreSQL host variants for the generalized Native service path. [Build a card catalog](getting-started.md#build-a-multi-module-service)

| Area | Supported behavior |
| --- | --- |
| Declarations | Supported module-level apps and static factories, local and relative imports, aliases, static routers and prefixes, and route registration order. Path parameters occupy a full segment; supported explicit converters are `str` and `int`. |
| Input and output | Supported typed path, query, header, cookie and JSON inputs. Typed models include nested models, optional values and lists within the declared schema. Output supports statically determined response shapes, response-model projection and structured errors. |
| Dependencies and state | Statically resolved nested dependencies, request-scoped caching, and typed app or module state with supported initialization and mutation. |
| Execution | The default `preserve` policy requires the compiler to prove the supported shared-state effects. `sequential` is an explicit opt-in for serial application-state access. Multiple clients can still connect. The policy changes which application interleavings are possible. |
| Suspension | The generalized path supports statically resolved nested async calls, multiple suspension points, and the bounded timer, TCP and PostgreSQL operations described below. It also supports bounded lifespan and statically resolved single-yield dependencies scoped to a function or request. |
| Transport | Debian 12 Linux x86-64, HTTP/1.1 over IPv4. Explicit external binding works on the Legacy and Generalized service paths. The order example uses the Legacy path. |

OpenAPI and interactive documentation are outside the generalized path's scope. Reserved framework paths retain their routing precedence so they cannot fall through to a user endpoint by mistake. [Service compiler design and detailed support matrix](../design/service-compiler.md)

<a id="v120-preview"></a>

## v1.2.0 additions

The Native profile extends static project resolution to local namespace packages within one project source root. It supports bounded app lifespan and statically resolved async single-yield dependencies with function and request scope. The typed request frame owns cleanup independently of final response-body ownership. Supported captures are scalar arguments and the typed `Request` context. [Resource lifetime boundaries](../design/v1.2.0-plan.md#resource-lifetime-boundaries)

The adoption check uses unmodified `hello-fastapi` and a separate project manifest. Pinned PgSTAC and Open WebUI sources are also inspected through the public CLI. Their remaining requirements include dynamic application or middleware construction, broader Python imports and dependencies, and external asynchronous I/O. [Adoption and deployment evidence](../design/v1.2.0-adoption.md)

Installer verification compares the files listed in the payload manifest to their recorded digests. The [qualification report](../benchmarks/v1.2.0-r1-s01.md) records the offline and rollback tests.

<a id="v130"></a>

## v1.3.0 additions

The Legacy and Generalized launchers accept an explicit IPv4 listener address. Eligible locked pure-Python sources can be resolved statically. The Native path supports mixed integer and floating-point comparisons, `AsyncContextManager` aliases, and `base64.b64encode(bytes)`. [Native dependencies](native-dependencies.md) See the [IPv4 listener guide](getting-started.md#bind-a-service-to-ipv4) for launch modes and startup errors.

The release has been checked against pinned versions of [FastAPI Calculator](https://github.com/bhagatpandey369/fastapi-calculator/tree/75eabc9fb0bd2fa6d851c43dd690411072346854) and [hello-fastapi](https://github.com/nateraw/hello-fastapi/tree/3bc81b282005586de0ecc013249884098064e896). At the pinned PgSTAC revision the first diagnostic is `typing.Type` in `stac_fastapi/pgstac/app.py`. At the pinned Open WebUI revision it is the `os` import in `open_webui/__init__.py`. [Adoption and deployment checks](../design/v1.3.0-plan.md#a4-adoption-and-deployment)

<a id="v140"></a>

## v1.4.0 additions

| Area | Verified scope |
| --- | --- |
| Startup configuration | Statically resolved `typing.Type[T]`, supported runtime environment reads during startup, and lexical Linux path expressions. [Static configuration](../design/v1.4.0-a1-static-compatibility.md) |
| External asynchronous I/O | Supported timers and bounded TCP exchanges with numeric IPv4 addresses, monotonic deadlines, and cancellation cleanup. [Operation limits](../design/v1.4.0-a2-async-io.md) |
| Native PostgreSQL SDK | One PostgreSQL endpoint, connection pools, typed prepared statements, transactions, and session cleanup. Supply the SDK connection string through the configured environment variable with explicit `sslmode=disable`. [SDK contract](../design/v1.4.0-a3-postgresql.md#native-interface-and-bounds) |
| Static asyncpg compatibility | The verified subset covers scoped pool leases and transactions, selected query and bulk-write calls, and ordered startup migrations. It uses one static, passwordless PostgreSQL URL and requires `postgresql = "trusted_plaintext"` in the service manifest. [Pinned upstream application](../design/v1.4.0-a4-postgresql-adoption.md) |

Use either PostgreSQL profile on a trusted or isolated network. The verified profiles explicitly use non-TLS transport. Native and Hybrid installers include the offline tools for PostgreSQL linking. PostgreSQL-enabled Native ELFs use packed relative relocations (`DT_RELR`) and require a loader exposing `GLIBC_ABI_DT_RELR`; the validated deployment target is Debian 12 x86-64 with glibc 2.36. [Final deployment evidence](../benchmarks/evidence/v1.4.0/r1/final/README.md)
