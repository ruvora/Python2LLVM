# v1.2.0 independent-app acceptance reference

The acceptance app is [Nathan Raw's hello-fastapi](https://github.com/nateraw/hello-fastapi/tree/3bc81b282005586de0ecc013249884098064e896) at `3bc81b282005586de0ecc013249884098064e896`. The pinned [upstream MIT license](https://github.com/nateraw/hello-fastapi/blob/3bc81b282005586de0ecc013249884098064e896/LICENSE) remains in the upstream checkout. The app is a small, stateless deployment example. This revision exercises path and optional query binding while staying within the approved subset. Keep every upstream source file intact and add only the adjacent project manifest to a clean source export. The Git blob ID for `main.py` is `a4903ebd101941c5fc7c4c414946dde608088758`.

## Frozen reference

| Item | Identity |
| --- | --- |
| Runtime | Debian 12 x86-64, CPython 3.14.8 |
| Direct runtime dependencies | FastAPI 0.167.0, Pydantic 2.14.4, Uvicorn 0.56.0 |
| Full dependency lock | [SHA-256-pinned Python requirements](../requirements-linux-amd64.txt), including Starlette 1.10.0 and all transitive wheels |
| Request and response files | [Ordered HTTP requests](requests.json) and [exact expected responses](expected.json) |
| Baseline | Two fresh CPython processes produced identical responses across the 9 requests. The published v1.1.0 Native CLI built the unmodified app, and its ELF matched the same 9 TCP responses. |

The comparison checks status, `Allow`, `Content-Length`, `Content-Type`, `Location`, and the exact UTF-8 response body. The bodies are recorded as JSON string values to preserve byte order and escapes. Server identity and date headers are intentionally variable. This app has no final application state. Package and lifecycle behavior is covered by separate source fixtures.

## Reproduce the TCP comparison

Use a clean source export of the pinned revision and install [the compiler suite's dependency lock](../requirements-linux-amd64.txt) into a CPython 3.14.8 virtual environment. Install offline with `pip install --no-index --find-links "$wheelhouse" --require-hashes -r "$fixture/../requirements-linux-amd64.txt"`, where `fixture` is the absolute path to this folder and `wheelhouse` is the directory with the locked wheels. The app's upstream dependency file is preserved as provenance.

Start `python -m uvicorn main:app --host 127.0.0.1 --port 18080 --lifespan on --no-access-log` from the exported app root. Run the comparator from a second shell.

```sh
python "$fixture/capture_tcp.py" --expect "$fixture/expected.json"
```

For Native verification, add `pyrustc.toml` from this fixture to the exported app root. Run `pyrustc check --project pyrustc.toml` and `pyrustc build --project pyrustc.toml -o ./service`, stop CPython, then start `./service --listen 127.0.0.1:18080` and run the same comparator.

The [reference scope probe](check_reference_scopes.py) also runs with the same locked Python environment. Its TCP trace confirms startup before the response, function cleanup before `http.response.start`, request cleanup after the final body send, and shutdown cleanup. Registration rejects a request-scoped yield dependency with a function-scoped child.
