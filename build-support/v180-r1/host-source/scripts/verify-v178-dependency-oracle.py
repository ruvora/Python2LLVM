"""Observe A7-A's dependency cache and scope ordering on CPython over TCP."""
import json
from contextlib import asynccontextmanager
from pathlib import Path
import runpy
import sys


ROOT = Path(__file__).resolve().parents[1]


def serve(port, receipt, fault=""):
    import uvicorn
    from fastapi import HTTPException

    sys.path.insert(0, str(ROOT))
    from compat.web.apps.fastapi_reference.app import create_app

    app = create_app()
    state = app.state.reference
    routes = {}
    for route in app.routes:
        if getattr(route, "path", None) in {"/dependencies", "/lifetime", "/lifetime-error"}:
            routes[route.path] = [
                {"parameter": dep.name, "callback": dep.call.__name__, "cache": dep.use_cache,
                 "declared_scope": dep.scope}
                for dep in route.dependant.dependencies
            ]

    if fault == "acquire":
        route = next(route for route in app.routes if getattr(route, "path", None) == "/lifetime")
        original = next(dep.call for dep in route.dependant.dependencies if dep.name == "function_value")

        async def fail_acquire():
            if fault == "acquire":
                state["events"].append("function:acquire-failed")
                raise HTTPException(status_code=503, detail="resource unavailable")
            async with asynccontextmanager(original)() as value:
                yield value

        app.dependency_overrides[original] = fail_acquire
    elif fault == "replace":
        route = next(route for route in app.routes if getattr(route, "path", None) == "/lifetime-error")
        original = route.dependant.dependencies[0].call

        async def fail_release():
            try:
                async with asynccontextmanager(original)() as value:
                    yield value
            finally:
                state["events"].append("request:cleanup-error")
                raise HTTPException(status_code=418, detail="cleanup failed")

        app.dependency_overrides[original] = fail_release

    async def observer(scope, receive, send):
        if scope["type"] == "lifespan":
            try:
                await app(scope, receive, send)
            finally:
                receipt.write_text(json.dumps({"declarations": routes, "state": state}, indent=2) + "\n",
                                   encoding="utf-8")
            return
        assert scope["type"] == "http"
        scope["asgi"]["spec_version"] = "2.4"
        path = scope["path"]

        async def observe_send(message):
            await send(message)
            if message["type"] == "http.response.start":
                state["events"].append(f"asgi:start:{path}")
            elif message["type"] == "http.response.body" and not message.get("more_body"):
                state["events"].append(f"asgi:end:{path}")

        await app(scope, receive, observe_send)
        state["events"].append(f"asgi:return:{path}")

    uvicorn.run(observer, host="127.0.0.1", port=port, http="h11", ws="none",
                loop="asyncio", access_log=False, log_level="error")


def verify(out):
    shared = runpy.run_path(str(ROOT / "scripts/verify-v178-http-a1.py"))
    server, request = shared["server"], shared["request"]
    out.mkdir(parents=True, exist_ok=False)
    observed = out / "observed.json"
    paths = ["/dependencies", "/dependencies", "/lifetime", "/lifetime-error"]
    with server([sys.executable, __file__, "--serve", str(observed)], out / "cpython.log") as port:
        replies = [request(port, "GET", path) for path in paths]
    assert [reply[0] for reply in replies] == [200, 200, 200, 409]
    assert all(json.loads(reply[2]) == {"first": 1, "second": 1, "third": 2} for reply in replies[:2])
    assert json.loads(replies[2][2]) == {"request": "request-resource", "function": "function-resource", "generation": 1}
    assert json.loads(replies[3][2]) == {"detail": "reference failure"}
    result = json.loads(observed.read_text())
    state = result["state"]
    trace = state["events"]
    assert trace[:2] == ["resource:startup", "app:startup"]
    assert trace[-2:] == ["app:shutdown", "resource:shutdown"]
    assert all(state[key] == 1 for key in ("startup", "shutdown", "resource_startup", "resource_shutdown"))
    normal = trace[trace.index("request:enter"):trace.index("asgi:return:/lifetime") + 1]
    assert normal == ["request:enter", "function:enter", "handler", "function:exit", "asgi:start:/lifetime",
                      "asgi:end:/lifetime", "request:exit", "asgi:return:/lifetime"], normal
    error = trace[trace.index("asgi:return:/lifetime") + 1:trace.index("asgi:return:/lifetime-error") + 1]
    assert error == ["request:enter", "request:exit", "asgi:start:/lifetime-error", "asgi:end:/lifetime-error",
                     "asgi:return:/lifetime-error"], error
    assert [row["cache"] for row in result["declarations"]["/dependencies"]] == [True, True, False]
    result["tcp"] = [{"path": path, "status": status, "body": json.loads(body)}
                     for path, (status, _, body) in zip(paths, replies)]
    (out / "dependency-oracle.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print("A7-A TCP dependency oracle: cache, lifetime, HTTPException, startup/shutdown passed")


def verify_failures(out):
    shared = runpy.run_path(str(ROOT / "scripts/verify-v178-http-a1.py"))
    server, request = shared["server"], shared["request"]
    out.mkdir(parents=True, exist_ok=False)
    evidence = {}
    expected = {
        "acquire": ("/lifetime", 503, "resource unavailable", [
            "request:enter", "function:acquire-failed", "request:exit"]),
        "replace": ("/lifetime-error", 418, "cleanup failed", [
            "request:enter", "request:exit", "request:cleanup-error"]),
    }
    for fault, (path, code, detail, effects) in expected.items():
        observed = out / f"{fault}.observed.json"
        with server([sys.executable, __file__, "--serve", str(observed), fault], out / f"{fault}.log") as port:
            status, _, body = request(port, "GET", path)
        assert (status, json.loads(body)) == (code, {"detail": detail})
        result = json.loads(observed.read_text())
        trace = result["state"]["events"]
        assert trace == ["resource:startup", "app:startup", *effects, f"asgi:start:{path}",
                         f"asgi:end:{path}", f"asgi:return:{path}", "app:shutdown", "resource:shutdown"], trace
        evidence[fault] = {"path": path, "status": status, "body": json.loads(body), "events": trace}
    (out / "dependency-fault-oracle.json").write_text(json.dumps(evidence, indent=2) + "\n", encoding="utf-8")
    print("A7-A TCP failure oracle: partial acquisition and cleanup-error replacement passed")


if __name__ == "__main__":
    if sys.argv[1] == "--serve":
        serve(int(sys.argv[-1]), Path(sys.argv[2]), sys.argv[3] if len(sys.argv) == 5 else "")
    elif sys.argv[1] == "--failures":
        verify_failures(Path(sys.argv[2]))
    else:
        verify(Path(sys.argv[1]))
