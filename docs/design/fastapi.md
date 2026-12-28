# FastAPI execution

The Native service path compiles supported FastAPI application patterns into an ELF. The released build verifies two reference app shapes, [order service](../../examples/order-service/) and [inventory service](../../examples/inventory-service/). They demonstrate supported declarations, dependencies and validation, async or sync handlers, shared state, streaming, and cleanup. [Compatibility guide](../guides/compatibility.md)

## Build boundary

The CLI resolves a `module:object` entry, checks the source and service shape, and selects the corresponding build plan. The service code generator compiles the supported user operations and links its guest objects with the prebuilt HTTP host. The shape checks reject declarations and effects that the selected path cannot preserve. [Service plan and linker](../../tools/packaging/service.py) · [Shape checks](../../tools/packaging/service_contract.py)

## Request execution

1. The host provides the request view and body through the transport ABI. The selected app plan runs the supported middleware and dependencies and binds and validates input.
2. The generated path invokes the handler and constructs the supported result or error response. Resource scopes determine the cleanup that belongs to the function, the request, or the app lifespan.
3. Once the response head has been published, the frame either finishes sending the response or follows the error or cancellation cleanup path. Supported background work and stream cleanup follow the selected response path. [HTTP transport](http-transport.md)

The v1.0.0 service executable listens on `127.0.0.1:PORT` over HTTP/1.1. Build the examples through `pyrustc` to check the product path. [Service build and deployment](../guides/getting-started.md#build-a-fastapi-service)
