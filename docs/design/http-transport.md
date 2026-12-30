# HTTP transport

The prebuilt transport host and the compiled app exchange request state and responses through a versioned C ABI. The interface uses opaque request, stream, and frame handles and fixed-width fields. The header is the reference for layouts and return values. [HTTP ABI v1](../../crates/web-runtime/native-http/pyr_http_v1.h)

| Operation | Ownership and scheduling |
| --- | --- |
| Read the request view or a header | The host owns the request and lends views for its lifetime. Header order and duplicates are retained by the view. |
| Read a body chunk | `OK` supplies owned bytes. `WAIT` registers readiness for the current generation. `END` reports EOF. |
| Publish the response head | The header data is borrowed for the call. A successful publication commits the head once. |
| Submit body bytes | `OK` transfers the complete buffer to the host. On `WAIT` or error, the caller retains ownership. The host handles partial socket writes. |
| Finish the body | Body acceptance, host transmission completion, and client receipt are separate events. |

The application side exposes `start`, `resume`, `cancel`, and `drop`. A generation identifies a live frame and prevents stale events from attaching to a reused frame. Cancellation is delivered at most once per live generation. The frame is dropped after cleanup completes. The host owns socket readiness and backpressure, while compiled callbacks implement the app's supported effects and cleanup. [Frame state helpers](../../crates/web-runtime/native-http/pyr_http_frame.c) · [Runtime transport](../../crates/web-runtime/src/transport.rs)

The [service launcher](../../tools/packaging/service-entry.c) defines the `--listen 127.0.0.1:PORT` invocation supported by v1.0.0. See the [FastAPI guide](fastapi.md) for the request execution boundary.

The v1.3.0 Native launchers use one IPv4 parser and socket bind helper. The Legacy entry passes the address as a 32-bit IPv4 value and the port as a 16-bit integer to the host. The existing guest callback ABI continues to carry request, frame, and response data. The Generalized path passes the typed socket address to the same transport. [IPv4 listener guide](../guides/getting-started.md#bind-a-service-to-ipv4)
