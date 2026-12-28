# Native HTTP foundation

This is the native HTTP/1 transport foundation for the framework plan in
[ROADMAP.md](../../docs/ROADMAP.md). It does not yet run original FastAPI or Django apps.

The compiler recognizes an actual `pyrustc.http` import and loads the bundled
Rust SDK automatically. No project SDK manifest is needed. Project modules and
local bindings keep their normal precedence. The SDK is compiled with the same
dated Rust toolchain, runtime build identity and target as the compiler.

```python
from pyrustc.http import Request, Response, Listener, bind

def handle(request: Request) -> Response:
    return Response(200, request.body())

listener: Listener = bind("127.0.0.1", 8080)
listener.serve(handle, 0, 1048576)
```

`Request.method()`, `target()`, `body()`, `headers()` and
`header_values(name)` expose immutable request snapshots. Bodies and header
values use binary `bytes`; headers preserve duplicates. `Response(status, body)`
creates an immutable response. `with_header(name, value)` returns a new response
and appends a header, allowing repeated Set-Cookie values. Status is restricted
to final 200–599 responses. Framing headers are owned by Hyper.

`bind(host, port)` supports port zero; `Listener.address()` returns the actual
address. `Listener.serve(handler, max_requests, max_body_bytes)` owns a local
Tokio reactor and returns the number of admitted requests after draining.
Zero max_requests runs until `close()`, SIGINT or SIGTERM. Admission stops at
the finite limit, but shutdown waits for those requests to complete; reserved
requests with a slow body are not counted as completed responses.

Limits in this initial transport are 256 connections, a 10-second header
deadline, a 30-second body deadline and a 5-second graceful drain. The body byte
limit is a required argument. Body-limit, malformed body and body-timeout
responses are 413, 400 and 408 respectively. Callback failures send a generic
500; the first original language error is propagated after server shutdown.

Callbacks and their captured objects remain on the calling thread. Long
synchronous callbacks can block that reactor, including signal processing.
Async callbacks, a bounded sync executor, ASGI/WSGI, streaming, WebSocket, TLS,
HTTP/2 and complete shutdown statistics remain pending. This foundation is not
a production-readiness or framework-compatibility declaration.

## Build and run

On Windows, prepare the repository toolchain and use `scripts/cargo.ps1`:

```powershell
.\scripts\cargo.ps1 run -p pyrustc -- build examples/web_native.py -O -o dist/web.exe
.\dist\web.exe
```

On a separate terminal, `/health` returns `native-http-ready` and binary POST
`/echo` returns the same body. The example listens on port 8080.

The Linux build uses a multi-stage image. The runtime image contains the native
app and its OS dependencies; Python and Rust build tools stay in the builder.

```powershell
docker build --target runtime --build-arg PYRUSTC_INPUT=examples/web_native.py -t pyrustc-native-http .
docker run --name pyrustc-native-http-test -p 127.0.0.1:18080:8080 pyrustc-native-http
```

The host port in this example is 18080. Stop that named container from another
terminal with `docker stop --time 10 pyrustc-native-http-test`.

## Verification

`web-runtime/tests/http.rs` uses actual TCP to verify binary bodies, duplicate
headers, owner-thread callbacks, body limits, error propagation and slow-body
draining. `compiler/tests/web_http.rs` compiles original Python source in debug
and optimized modes and runs it with an empty PATH and no Python environment.
It also checks project module and stub-only precedence. `sdk_bindings.rs`
checks canonical native symbol collisions with user bindings.

The reference FastAPI/Django environment and Pydantic CoreSchema subset probe
in `compat/web` are separate evidence. Their support matrix retains native
framework execution as pending.
