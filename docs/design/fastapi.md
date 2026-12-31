# FastAPI execution

The Native service path compiles supported FastAPI application patterns into an ELF. The released build verifies reference app shapes including [order service](../../examples/order-service/) and [inventory service](../../examples/inventory-service/). They demonstrate supported declarations, dependencies and validation, async or sync handlers, shared state, streaming, and cleanup. [Compatibility guide](../guides/compatibility.md)

## Build boundary

The CLI resolves a `module:object` entry, checks the source and service shape, and selects the corresponding build plan. The service code generator compiles the supported user operations and links its guest objects with the prebuilt HTTP host. The shape checks reject declarations and effects that the selected path cannot preserve. [Service plan and linker](../../tools/packaging/service.py) · [Shape checks](../../tools/packaging/service_contract.py)

## Request execution

1. The host provides the request view and body through the transport ABI. The selected app plan runs the supported middleware and dependencies and binds and validates input.
2. The generated path invokes the handler and constructs the supported result or error response. Resource scopes determine the cleanup that belongs to the function, the request, or the app lifespan.
3. Once the response head has been published, the frame either finishes sending the response or follows the error or cancellation cleanup path. Supported background work and stream cleanup follow the selected response path. [HTTP transport](http-transport.md)

Both v1.3.0 Native service hosts serve HTTP/1.1, default to loopback, and accept explicit IPv4 binding. Build the examples through `pyrustc` to check the product path. [Service build and deployment](../guides/getting-started.md#bind-a-service-to-ipv4)

## Generalized Native path

The public CLI resolves the service entry and constructs a route graph, typed schemas, binding and response rules, dependency order, state initialization, and effect information. These feed Service HIR and MIR. VerifiedMir checks the supported lowering invariants before LLVM emits the app object; the object links with the common prebuilt host.

The installed generalized host enables this path. The order example keeps its approved legacy path. The inventory service uses the generalized path under the default `preserve` concurrency policy. The card and product catalogs explicitly request `sequential` to serialize application-state access. The generalized path retains live request state across its supported checkpoints and applies the host's completion and cancellation contract. [Service compiler design](service-compiler.md) · [Current support contract](../guides/compatibility.md#generalized-native-services)
