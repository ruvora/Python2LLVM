# Compatibility

The approved product baseline is V180-r1 on **Debian 12 Linux x86-64**. The `native` and `hybrid` build profiles are explicit choices in `pyrustc.toml`.

| Area | Verified scope |
| --- | --- |
| Native CLI | Supported typed Python operations, functions, and module layouts compiled to ELF. Signed integers use `i64` storage. |
| Native HTTP | Supported FastAPI declarations and initialization, path and body binding, models, middleware, dependency scopes, sync and async endpoints, response projection, streaming, and cancellation. |
| Hybrid CLI | Selected compatibility workloads. The original `filetype` 1.2.0 console entry point is a verified example. |
| Deployment | Native executables run on the validated Linux target with the required system libraries. |

The [order](../../examples/order-service/) and [inventory](../../examples/inventory-service/) examples show the supported FastAPI app shapes. Eligibility depends on their declarations, models, calls, and effects. Arbitrary app structures and general CPython C-extension interoperability are outside the verified scope. [FastAPI execution design](../design/fastapi.md)

The v1.0.0 service launcher accepts `--listen 127.0.0.1:PORT` and serves HTTP/1.1. External binding, IPv6, built-in TLS termination, and HTTP/2 are outside the verified deployment scope for this release. [HTTP transport](../design/http-transport.md)

Use `pyrustc check --project pyrustc.toml` before building. Exit code `1` reports source or profile support issues, `2` reports command or project configuration errors, and `3` reports build environment or tool errors. [Diagnostics and rollback](getting-started.md#cache-diagnostics-and-rollback)

## v1.1.0 release candidate

The generalized Native service path is available in candidate installations that include the generalized HTTP host. The published v1.0.0 package uses the baseline behavior described above. [Candidate build guide](getting-started.md#try-the-v110-candidate-service-path)

| Area | Candidate support |
| --- | --- |
| Declarations | Supported module-level apps and static factories, local and relative imports, aliases, static routers and prefixes, and route registration order. Path parameters occupy a full segment; supported explicit converters are `str` and `int`. |
| Input and output | Supported typed path, query, header, cookie and JSON inputs. Typed models include nested models, optional values and lists within the declared schema. Output supports statically determined response shapes, response-model projection and structured errors. |
| Dependencies and state | Statically resolved nested dependencies, request-scoped caching, and typed app or module state with supported initialization and mutation. |
| Execution | The default `preserve` policy requires the compiler to prove the supported shared-state effects. `sequential` is an explicit opt-in for serial application-state access. Multiple clients can still connect. The policy changes which application interleavings are possible. |
| Suspension | The generalized path supports the verified leading `await asyncio.sleep(0)` checkpoint pattern. Broader await behavior, arbitrary thread-pool interleavings, and yield dependencies remain outside this path's declared scope. |
| Transport | Debian 12 Linux x86-64, HTTP/1.1 over IPv4 loopback. The previously approved order example continues using the legacy service path. |

OpenAPI and interactive documentation are outside the generalized path's scope. Reserved framework paths retain their routing precedence so they cannot fall through to a user endpoint by mistake. [Service compiler design and detailed support matrix](../design/service-compiler.md)
