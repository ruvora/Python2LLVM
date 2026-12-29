"""Check scope boundaries in the locked CPython environment over loopback TCP."""

from contextlib import asynccontextmanager
import http.client
import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory

from fastapi import Depends, FastAPI
from fastapi.exceptions import DependencyScopeError

from capture_tcp import wait_for_server


def start_reference(trace_path, port):
    import uvicorn

    def record(event):
        with trace_path.open("a", encoding="utf-8") as trace:
            trace.write(event + "\n")

    @asynccontextmanager
    async def lifespan(app):
        record("app.enter")
        try:
            yield
        finally:
            record("app.exit")

    async def request_resource():
        record("request.enter")
        try:
            yield 1
        finally:
            record("request.exit")

    async def function_resource(value: int = Depends(request_resource)):
        record("function.enter")
        try:
            yield value + 1
        finally:
            record("function.exit")

    app = FastAPI(lifespan=lifespan)

    @app.get("/")
    async def endpoint(value: int = Depends(function_resource, scope="function")):
        record("endpoint")
        return {"value": value}

    async def invalid_parent(value: int = Depends(function_resource, scope="function")):
        yield value

    async def invalid_endpoint(value: int = Depends(invalid_parent)):
        return value

    try:
        app.get("/invalid")(invalid_endpoint)
    except DependencyScopeError:
        record("invalid.request_to_function")
    else:
        raise AssertionError("request-scoped generator accepted a function-scoped child")

    async def trace_response(scope, receive, send):
        async def logged_send(message):
            if message["type"] == "http.response.start":
                record("response.start")
            await send(message)
            if message["type"] == "http.response.body" and not message.get("more_body", False):
                record("response.body.complete")

        await app(scope, receive, logged_send)

    uvicorn.run(trace_response, host="127.0.0.1", port=port, lifespan="on", access_log=False)


def check_reference():
    port = 18081
    with TemporaryDirectory() as directory:
        trace = Path(directory) / "events"
        with subprocess.Popen([sys.executable, __file__, str(trace), str(port)]) as server:
            try:
                wait_for_server(port)
                connection = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
                try:
                    connection.request("GET", "/", headers={"Connection": "close"})
                    response = connection.getresponse()
                    assert (response.status, response.read()) == (200, b'{"value":2}')
                finally:
                    connection.close()
            finally:
                server.terminate()
                server.wait(timeout=10)
        actual = trace.read_text(encoding="utf-8").splitlines()
    expected = [
        "invalid.request_to_function",
        "app.enter",
        "request.enter",
        "function.enter",
        "endpoint",
        "function.exit",
        "response.start",
        "response.body.complete",
        "request.exit",
        "app.exit",
    ]
    assert actual == expected, actual
    print(json.dumps(actual, indent=2))


if __name__ == "__main__":
    if len(sys.argv) == 3:
        start_reference(Path(sys.argv[1]), int(sys.argv[2]))
    else:
        check_reference()
