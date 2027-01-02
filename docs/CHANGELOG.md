# Changelog

## v1.4.0

- Added supported startup environment reads, static Linux path expressions, and `typing.Type[T]` annotations.
- Added bounded asynchronous timers and numeric IPv4 TCP exchanges with monotonic deadlines and verified cleanup.
- Added Native PostgreSQL pools, typed prepared queries, transactions, and a statically supported subset of asyncpg. The pinned upstream users service builds from its original source.
- Qualified Debian 12 x86-64 deployment and PostgreSQL ELF linking with packed relative relocations. Passed all 80 quantitative gates with zero exceptions. [Release notes](releases/v1.4.0.md)

## v1.3.0

- Added mixed integer and floating-point comparisons, `AsyncContextManager` aliases, `base64.b64encode(bytes)`, and static resolution of eligible locked pure-Python dependencies.
- Added nested async calls with multiple suspension points and verified frame cleanup on cancellation and failure.
- Added explicit IPv4 binding to Legacy and Generalized Native HTTP services, with loopback as the default.
- Qualified the pinned FastAPI Calculator and hello-fastapi projects, offline deployment and rollback. Passed all 76 performance gates with zero exceptions. [Release notes](releases/v1.3.0.md)

## v1.2.0

- Added static resolution of supported local namespace packages and nested imports.
- Added bounded FastAPI lifespan and async single-yield dependencies with function and request scope.
- Reduced request buffering, binding, and scheduling costs on the shared Native HTTP path.
- Added version-aware rollback coverage across the v1.1.0 and v1.2.0 installer layouts. [Release notes](releases/v1.2.0.md)
- Built the common Native HTTP host with ThinLTO and passed all 44 Rust-relative gates and all 20 v1.1.0 regression gates. Both A8 CPU gates passed at the existing 90% lower-confidence-bound requirement. [S01 qualification](benchmarks/v1.2.0-r1-s01.md)

## v1.1.0

- Added a common Native compilation path for supported multi-module FastAPI services. It compiles typed binding and model projection, dependency calls and request-scoped caching, and statically analyzed application and module state.
- Added an explicit sequential service execution policy for compatible deployments that choose serialized application-state access. The default preserves the supported concurrency contract.
- Added TCP and deployment coverage for the inventory service, two catalog applications, and an independent packaged Parcel Ledger application. [Supported patterns](guides/compatibility.md#generalized-native-services)

- Passed 42/44 Rust-relative performance gates and 20/20 v1.0.0 relative regression gates. A8-A and A8-B CPU remain `UNRESOLVED` with two v1.1.0-only release exceptions. [Release record](../archive/releases/v1.1.0/official-release.md)

## v1.0.0 (V180-r1)

- Provided the Linux x86-64 installer, public `check` and `build` commands, project configuration, diagnostics, cache reuse, and rollback.
- Published a bilingual introduction, the runnable CLI example, and guides for installation, compatibility, and architecture.
- Validated both Native and Hybrid profiles and the public Native builds of the order and inventory services.
- Passed 36 service performance gates and the approved release and restoration checks. [Release record](../archive/releases/v1.0.0/official-release.md)

The [V181 development record](../archive/pre-1.0.0/experiments/v181-service-benchmarks.md) tracks candidate experiments separately.
