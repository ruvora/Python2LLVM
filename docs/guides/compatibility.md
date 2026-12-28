# Compatibility

The approved product baseline is V180-r1 on **Debian 12 Linux x86-64**. The `native` and `hybrid` build profiles are explicit choices in `pyrustc.toml`.

| Area | Verified scope |
| --- | --- |
| Native CLI | Supported typed Python operations, functions, and module layouts compiled to ELF. Signed integers use `i64` storage. |
| Native HTTP | Supported FastAPI declarations and initialization, path and body binding, models, middleware, dependency scopes, sync and async endpoints, response projection, streaming, and cancellation. |
| Hybrid CLI | Selected compatibility workloads. The original `filetype` 1.2.0 console entry point is a verified example. |
| Deployment | Native executables run on the validated Linux target with the required system libraries. |

For FastAPI, consult the [order](../../examples/order-service/) and [inventory](../../examples/inventory-service/) source examples and the [request execution design](../design/architecture-design-v178/00-end-to-end-fastapi-execution.md). The public service compiler selects supported app structures and reports unsupported cases. Its current contract covers the validated declarations, models, calls, and effects. Arbitrary app structures and general CPython C-extension interoperability are outside that contract.

V180's documented service binding is loopback. External IPv4 binding was checked in the V181 development candidate. IPv6, built-in TLS termination, and HTTP/2 are outside the V181 scope. [IPv4 design and validation conditions](../design/architecture-design-v181/00-ipv4-and-comparison.md)

Use `pyrustc check --project pyrustc.toml` before building. Exit code `1` reports source or profile support issues, `2` reports command or project configuration errors, and `3` reports build environment or tool errors. [Full diagnostics and profile guide](v180-user-guide.md#프로파일과-오류)
