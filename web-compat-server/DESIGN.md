# Native HTTP bridge

This crate connects native dynamic callables to the existing HTTP/1 transport. ASGI and WSGI source apps execute as native AOT binaries; original FastAPI and Django execution remains a separate incomplete gate.

`from pyrustc_web import serve_asgi, serve_wsgi` resolves to the actual native initializer when no project source shadows that module. Both functions take a positional application and keyword options `host`, `port`, `max_requests` (zero means until shutdown), `max_body_bytes`, `max_response_bytes` and `shutdown_timeout_ms`. ASGI also accepts `lifespan=True`; unsupported lifespan applications require explicit `lifespan=False`. The call owns its server loop and returns the admitted request count after shutdown, or propagates the original application error. Nesting an active Tokio runtime is rejected.

## Ownership

The HTTP reactor runs on its own Rust thread. Requests, response bytes and acknowledgement channels cross that boundary. The `Heap`, Python `Value`s, callbacks and their roots stay on the original owner thread in a Tokio current-thread `LocalSet`. No `unsafe Send` wrapper or Python interpreter is used.

Every synchronous host heap operation uses `Heap::native_host_scope`. Allocation, metadata reads and `RootGuard::get` can pin values, so none runs under the long-lived serve call's frame directly. Explicit roots preserve session/application/coroutine values across actual I/O awaits. The physical scope ends before awaiting.

## ASGI

`pyrustc_web.serve_asgi` calls the original application once per scope with an actual HTTP scope dictionary and native receive/send callables. Receive supplies the bounded, fully read HTTP body as one final `http.request`. Later receives wait for real disconnect or completed response. Duplicate header values and binary bodies remain bytes. HTTP version, method, decoded path, raw path/query, client/server endpoints and lifespan state are provided. The current transport supports final statuses 200–599 and ordinary HTTP/1 requests.

Receive/send return actual native coroutines. They yield only opaque operation identities registered in the local session. The driver resolves that specific I/O operation, then resumes the original coroutine once. It rejects unknown scheduling values; it does not replay callbacks, drain arbitrary awaitables, or emulate asyncio tasks. External I/O, Task, WebSocket, TLS, HTTP/2 and trailers remain explicit boundaries.

Each HTTP request and lifespan application owns a real native Context copied from the server caller's initial context. A synchronous `context_scope` wraps each source call/resume, WSGI iteration/close, and source exception formatting. It is released before every transport await, so interleaved LocalSet applications cannot inherit another request's ContextVar values. Lifespan keeps its independent context through startup/shutdown; sharing with HTTP remains explicit through `scope.state`. Coroutines themselves do not automatically capture context. See [the native context contract](../web-compat-runtime/CONTEXTVARS.md).

Response start is buffered until the first body event. Body send waits for the independent transport's frame acknowledgement, retaining backpressure. The acknowledgement means the reactor accepted the frame for HTTP transmission, not proof that a remote peer consumed it. HEAD and bodyless responses drain application bytes without transmitting them. Reaching Content-Length does not cancel the app's final empty body: a reactor drain preserves its acknowledgement and admission lifetime. Length mismatches, duplicate start/final messages and sends to disconnected clients fail visibly.

An enabled lifespan invokes a distinct application coroutine before accepting HTTP requests. Startup/shutdown messages and acknowledgements drive that same coroutine; request `state` is a shallow copy of lifespan state. Shutdown first closes admissions and drains/disconnects HTTP scopes, then sends lifespan shutdown. A bounded grace period requires cooperative applications; forced cancellation does not claim complete arbitrary asynchronous cleanup.

## WSGI

The original two-argument callable and returned iterable run on the owner thread. `start_response` supports deferred headers, `exc_info` replacement before commit and re-raising after commit. Its synchronous write callable waits for the independent network acknowledgement. Iteration accepts bytes, flushes each chunk and calls an available close method on success or failure.

Empty yielded chunks retain replaceable headers until nonempty output or exhaustion, as PEP 3333 specifies. CPython's `wsgiref.SimpleHandler` commits on an empty yielded chunk, so that server-specific timing is not claimed as exact compatibility. The differential fixture compares replacement before output, ordinary bytes/write/close and committed exception propagation using the actual CPython handler.

The environ is an actual dict, with CGI/headers decoded using Latin-1, a native filelike input and error stream, and `wsgi.multithread=False`, `wsgi.multiprocess=False`. WSGI callbacks can block the owner thread; network writes continue independently.

`WsgiInput`/`WsgiErrors` are honestly named native filelike types. Input provides bounded buffered `read`, `readline`, `readlines` and iteration; errors writes UTF-8 to the actual stderr and supports write/writelines/flush. This does not claim a complete `io` module or a streaming request-body API.

## Error and lifetime rules

An error before response commit produces HTTP 500; after commit it aborts the stream. The original native exception stays rooted for reporting to the serve caller. Returning with an unawaited native receive/send operation is rejected even if its coroutine already set a final-body flag. Session registry entries are weak and removed when a request ends. Escaped receive/send functions reject use after retirement. Request scopes are collected without retaining pins in the server call frame.

The reference harness hashes each source and keeps a CPython 3.14 source-callable golden. ASGI's reference uses real asyncio queues/tasks only inside the separate CPython oracle; WSGI's reference uses `wsgiref.SimpleHandler`. Native tests compile debug/optimized binaries, hide their Python sources, clear PATH and exercise actual localhost HTTP. These are bridge tests, not evidence that either original framework imports or serves successfully. Linux image/UID/dependency/notices verification is a separate packaging gate.

Protocol references: [ASGI HTTP](https://asgi.readthedocs.io/en/stable/specs/www.html), [ASGI lifespan](https://asgi.readthedocs.io/en/stable/specs/lifespan.html), [WSGI PEP 3333](https://peps.python.org/pep-3333/).
