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
