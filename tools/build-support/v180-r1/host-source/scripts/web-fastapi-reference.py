"""Run real FastAPI on CPython and record reference evidence; not native support."""
from __future__ import annotations

import argparse
from datetime import datetime, timezone
import hashlib
import importlib.metadata
import json
from pathlib import Path
import platform
import sys
import traceback

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
PACKAGES = ("fastapi", "starlette", "pydantic", "pydantic-core", "anyio", "httpx", "httpx2", "python-multipart")


def digest(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def traced(app, state, messages):
    async def application(scope, receive, send):
        async def observed_send(message):
            if scope["type"] == "http":
                event = {"Path": scope["path"], "Type": message["type"]}
                if message["type"] == "http.response.start":
                    event["Status"] = message["status"]
                elif message["type"] == "http.response.body":
                    body = message.get("body", b"")
                    event.update(Bytes=len(body), Sha256=hashlib.sha256(body).hexdigest(), MoreBody=message.get("more_body", False))
                    if not message.get("more_body", False):
                        state["events"].append("response:end:"+scope["path"])
                messages.append(event)
            await send(message)
        await app(scope, receive, observed_send)
    return application


async def http_checks(results):
    import anyio
    from asgi_lifespan import LifespanManager
    from httpx import ASGITransport, AsyncClient
    from compat.web.apps.fastapi_reference.app import create_app
    app = create_app()
    state, messages = app.state.reference, []

    async def check(name, action):
        try:
            evidence = await action()
            results.append(dict(Name=name, Status="pass", Evidence=evidence, Execution="CPython-ASGI-in-process", Native="pending"))
        except Exception as error:
            results.append(dict(Name=name, Status="fail", Error=repr(error), Traceback=traceback.format_exc(), Native="pending"))

    async with LifespanManager(app) as manager:
        async with AsyncClient(transport=ASGITransport(app=traced(manager.app, state, messages)), base_url="http://reference") as client:
            async def health():
                response = await client.get("/health")
                assert response.status_code == 200 and response.json() == {"ok": True, "framework": "fastapi"}
                assert response.headers["x-reference-framework"] == "fastapi"
                return dict(Status=response.status_code, Body=response.json(), MiddlewareHeader=response.headers["x-reference-framework"])
            await check("routing-health-middleware", health)

            async def route_errors():
                missing, wrong = await client.get("/not-found"), await client.post("/health")
                assert missing.status_code == 404 and wrong.status_code == 405
                assert "GET" in wrong.headers["allow"]
                return dict(NotFound=missing.status_code, MethodNotAllowed=wrong.status_code, Allow=wrong.headers["allow"])
            await check("routing-404-405", route_errors)

            async def model():
                response = await client.post("/v1/items/7?q=example", json={"title": "  Example  ", "price": "12.50", "details": {"labels": ["한글", "rust"]}})
                body = response.json()
                assert response.status_code == 200 and body == {"name": "Example", "price": "12.50", "quantity": 1, "labels": ["한글", "rust"]}
                assert "private_secret" not in body
                return dict(Status=response.status_code, Body=body, PrivateFieldFiltered=True)
            await check("pydantic-nested-alias-default-validator-serializer-response-filter", model)

            async def integer():
                count = 2**100
                response = await client.post("/v1/items/7", json={"title": "big integer", "price": "1.25", "quantity": count})
                assert response.status_code == 200 and response.json()["quantity"] == count
                return dict(Quantity=count, PreservedBeyondI64=True)
            await check("pydantic-python-integer-beyond-i64", integer)

            async def invalid_model():
                response = await client.post("/v1/items/7", json={"title": " ", "price": "-1", "unexpected": True})
                body = response.json()
                assert response.status_code == 422
                assert {tuple(e["loc"]) for e in body["detail"]} == {("body", "title"), ("body", "price"), ("body", "unexpected")}
                return dict(Status=response.status_code, Errors=body["detail"])
            await check("validation-422-custom-constraint-extra", invalid_model)

            async def missing_and_json():
                missing = await client.post("/v1/items/7", json={"price": "1"})
                malformed = await client.post("/v1/items/7", content=b"{bad json", headers={"content-type": "application/json"})
                assert missing.status_code == malformed.status_code == 422
                assert missing.json()["detail"][0]["loc"] == ["body", "title"]
                assert malformed.json()["detail"][0]["type"] == "json_invalid"
                return dict(Missing=missing.json(), MalformedJson=malformed.json())
            await check("validation-missing-malformed-json", missing_and_json)

            async def parameters():
                response = await client.get("/v1/lookup/17?count=3", headers={"cookie": "session=cookie-value", "x-example": "header-value"})
                assert response.json() == {"item_id": 17, "count": 3, "cookie": "cookie-value", "header": "header-value"}
                invalid = await client.get("/v1/lookup/not-an-int?count=0")
                assert invalid.status_code == 422
                assert {tuple(e["loc"]) for e in invalid.json()["detail"]} == {("path", "item_id"), ("query", "count")}
                return dict(Body=response.json(), Invalid=invalid.json())
            await check("path-query-cookie-header-extraction", parameters)

            async def dependency_cache():
                response = await client.get("/dependencies")
                assert response.json() == {"first": 1, "second": 1, "third": 2}
                return response.json()
            await check("depends-cache-and-use-cache-false-sync-threadpool", dependency_cache)

            async def dependency_override():
                app.dependency_overrides[app.state.cached_dependency] = lambda: 99
                try:
                    response = await client.get("/dependencies")
                    assert response.json() == {"first": 99, "second": 99, "third": 99}
                    return response.json()
                finally:
                    app.dependency_overrides.clear()
            await check("depends-overrides", dependency_override)

            async def yield_scopes():
                state["events"].clear()
                response = await client.get("/lifetime")
                events = state["events"].copy()
                assert response.status_code == 200 and response.json()["generation"] == 1
                assert events.index("function:exit") < events.index("response:end:/lifetime") < events.index("request:exit")
                again = await client.get("/lifetime")
                assert again.json()["generation"] == 1 and state["resource_startup"] == 1
                return dict(Body=response.json(), EventOrder=events, LifespanResourceInstances=state["resource_startup"])
            await check("depends-function-request-lifespan-scopes", yield_scopes)

            async def exception_cleanup():
                state["events"].clear()
                response = await client.get("/lifetime-error")
                assert response.status_code == 409 and response.json() == {"detail": "reference failure"}
                assert state["events"].count("request:enter") == state["events"].count("request:exit") == 1
                return dict(Status=response.status_code, Events=state["events"].copy())
            await check("http-exception-yield-cleanup", exception_cleanup)

            async def security():
                missing = await client.get("/protected")
                invalid = await client.get("/protected", headers={"authorization": "Bearer wrong-token"})
                denied = await client.get("/protected", headers={"authorization": "Bearer guest-token"})
                allowed = await client.get("/protected", headers={"authorization": "Bearer reader-token"})
                assert missing.status_code == invalid.status_code == 401
                assert missing.headers["www-authenticate"] == invalid.headers["www-authenticate"] == "Bearer"
                assert denied.status_code == 403 and allowed.status_code == 200
                assert allowed.json()["scopes"] == ["items:read"]
                return dict(Missing=401, Invalid=401, InsufficientScope=403, Allowed=allowed.json(), TokenKind="opaque reference fixture; no JWT cryptography")
            await check("security-bearer-oauth2-dependency-scopes", security)

            async def background():
                state["events"].clear()
                response = await client.post("/background")
                events = state["events"].copy()
                assert response.status_code == 202
                assert events.index("response:end:/background") < events.index("background:first") < events.index("background:second")
                return dict(Status=202, EventOrder=events)
            await check("background-after-response-in-order", background)

            async def upload():
                content = bytes(range(256))*4096
                response = await client.post("/upload", files={"file": ("binary.dat", content, "application/octet-stream")})
                assert response.status_code == 200
                assert response.json() == {"filename": "binary.dat", "content_type": "application/octet-stream", "size": len(content), "sha256": hashlib.sha256(content).hexdigest()}
                return response.json()
            await check("multipart-upload-one-mib-binary", upload)

            async def stream():
                state["events"].clear()
                messages.clear()
                response = await client.get("/stream")
                body_events = [m for m in messages if m["Type"] == "http.response.body"]
                assert response.content == b"first\nsecond\nthird\n"
                assert len([m for m in body_events if m["Bytes"]]) == 3
                assert body_events[-1]["MoreBody"] is False
                assert state["events"].count("stream:closed") == 1
                return dict(Body=response.text, ASGIBodyEvents=body_events, Scope="ASGI chunks only; real socket backpressure/disconnect pending")
            await check("streaming-asgi-chunks-and-cleanup", stream)

            async def contexts():
                responses = []
                async def request(index):
                    value = f"request-{index}"
                    response = await client.get("/context", headers={"x-request-id": value})
                    assert response.json() == {"before": value, "after": value}
                    responses.append(response.json())
                async with anyio.create_task_group() as group:
                    for i in range(20):
                        group.start_soon(request, i)
                assert len(responses) == 20
                return dict(ConcurrentRequests=20, ContextsIsolated=True)
            await check("contextvar-concurrent-request-isolation", contexts)

            async def binary_headers():
                response = await client.get("/headers")
                cookies = response.headers.get_list("set-cookie")
                assert response.content == b"\x00\xff" and len(cookies) == 2
                return dict(BodyHex=response.content.hex(), SetCookie=cookies)
            await check("binary-body-duplicate-set-cookie", binary_headers)

            async def openapi():
                response = await client.get("/openapi.json")
                schema = response.json()
                assert response.status_code == 200 and "Item" in schema["components"]["schemas"]
                assert schema["paths"]["/protected"]["get"]["security"] == [{"OAuth2PasswordBearer": ["items:read"]}]
                assert "/v1/items/{item_id}" in schema["paths"] and "422" in schema["paths"]["/v1/items/{item_id}"]["post"]["responses"]
                canonical = json.dumps(schema, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode()
                output = ROOT / "target/web-compat/fastapi-openapi.json"
                output.parent.mkdir(parents=True, exist_ok=True)
                output.write_bytes(canonical+b"\n")
                docs = await client.get("/docs")
                assert docs.status_code == 200 and "swagger-ui" in docs.text
                return dict(Paths=len(schema["paths"]), SchemaSha256=hashlib.sha256(canonical).hexdigest(), OpenAPI=schema["openapi"], DocsStatus=docs.status_code)
            await check("openapi-models-validation-security-and-docs", openapi)
        assert state["startup"] == state["resource_startup"] == 1
    assert state["shutdown"] == state["resource_shutdown"] == 1
    results.append(dict(Name="lifespan-startup-resource-shutdown-once", Status="pass", Native="pending",
                        Evidence={k: state[k] for k in ("startup", "shutdown", "resource_startup", "resource_shutdown")}))


def websocket_checks(results):
    from fastapi.testclient import TestClient
    from starlette.websockets import WebSocketDisconnect
    from compat.web.apps.fastapi_reference.app import create_app
    app = create_app()
    try:
        with TestClient(app) as client:
            denied = False
            try:
                with client.websocket_connect("/ws/echo?token=wrong", subprotocols=["reference"]):
                    pass
            except WebSocketDisconnect as error:
                assert error.code == 1008
                denied = True
            assert denied
            with client.websocket_connect("/ws/echo?token=socket-token", subprotocols=["reference"]) as connection:
                assert connection.accepted_subprotocol == "reference"
                connection.send_text("hello 한글")
                assert connection.receive_text() == "HELLO 한글"
                connection.send_bytes(b"\x00\xff\x01")
                assert connection.receive_bytes() == b"\x01\xff\x00"
            assert app.state.reference["websocket_active"] == 0
        results.append(dict(Name="websocket-depends-denial-subprotocol-text-bytes-disconnect", Status="pass", Native="pending",
                            Evidence=dict(DeniedCode=1008, Subprotocol="reference", ActiveAfterClose=0, Transport="Starlette TestClient in-process; real network pending")))
    except Exception as error:
        results.append(dict(Name="websocket-depends-denial-subprotocol-text-bytes-disconnect", Status="fail", Error=repr(error), Traceback=traceback.format_exc(), Native="pending"))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=ROOT / "target/web-compat/fastapi-reference.json")
    args = parser.parse_args()
    if sys.implementation.name != "cpython" or sys.version_info[:2] != (3, 14):
        raise SystemExit("Use target/web-compat/venv/Scripts/python.exe (CPython 3.14)")
    assert importlib.metadata.version("fastapi") == "0.167.0", "Do not substitute the requested FastAPI release"
    import anyio
    results = []
    try:
        anyio.run(http_checks, results)
        websocket_checks(results)
    except Exception as error:
        results.append(dict(Name="runner-lifespan", Status="fail", Error=repr(error), Traceback=traceback.format_exc(), Native="pending"))
    app_source = ROOT / "compat/web/apps/fastapi_reference/app.py"
    lock = ROOT / "compat/web/locks/windows-cpython314/requirements.txt"
    result = dict(SchemaVersion=1, GeneratedAtUtc=datetime.now(timezone.utc).isoformat(),
        Execution="CPython-reference-only", NativeFrameworkSupport="not-implemented",
        Python=dict(Version=sys.version, Executable=sys.executable, Platform=platform.platform()),
        Versions={name: importlib.metadata.version(name) for name in PACKAGES},
        AppSourceSha256=digest(app_source), RunnerSha256=digest(__file__), LockSha256=digest(lock),
        Passed=sum(r["Status"] == "pass" for r in results), Failed=sum(r["Status"] == "fail" for r in results), Cases=results,
        Pending=["pyrustc compilation/execution of original framework and app", "pydantic-core native ABI port",
                 "native ASGI event conformance", "real listener stream backpressure/cancellation and WebSocket", "upstream suite breadth and other selected extras"])
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(result, ensure_ascii=False, indent=2)+"\n", encoding="utf-8")
    print(f"FastAPI CPython reference: {result['Passed']} passed, {result['Failed']} failed; native support pending")
    print(args.output)
    for r in results:
        if r["Status"] == "fail":
            print(r["Name"], r["Traceback"])
    raise SystemExit(bool(result["Failed"]))


if __name__ == "__main__":
    main()
