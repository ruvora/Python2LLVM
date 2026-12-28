"""Run the generated synchronous service ELF against the CPython endpoints."""

import argparse
import asyncio
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import http.client
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import types

from check_model_schema import INVENTORY, load_reference
from check_route_graph import FIXTURES, run_inspector, write
from oracle import asgi_response
from route_graph import service_analyzer
from service_ir import compiler_input


SOURCE = """\
from fastapi import FastAPI, HTTPException as RequestError
from pydantic import BaseModel, Field

app = FastAPI(openapi_url=None)

class Piece(BaseModel):
    label: str = Field(min_length=1)
    note: str | None = None

class Parcel(BaseModel):
    piece: Piece
    quantities: list[int] = Field(min_length=1)
    weights: list[float] = Field(default=[])
    flags: list[bool] = Field(default=[])
    labels: list[str] = Field(default=[])

@app.get("/scalar/{units}")
def scalar(units: int, flag: bool, rate: float) -> float:
    if flag and units > 1:
        return rate * 2.0
    return rate

@app.post("/parcel")
def parcel(payload: Parcel) -> int:
    piece = payload.piece
    note = piece.note
    quantities = payload.quantities
    total = len(piece.label) + quantities[0] + len(quantities) + len(payload.weights)
    if len(payload.flags) > 0 and payload.flags[0]:
        total = total + 1
    if len(payload.labels) > 1:
        total = total + len(payload.labels[1])
    if note is None:
        return total
    return total + len(note)

@app.delete("/empty", status_code=204, response_model=None)
def empty() -> None:
    return None

class Internal(BaseModel):
    count: int
    token: str
    piece: Piece

class Public(BaseModel):
    piece: Piece
    count: int = Field(serialization_alias="quantity")

@app.post("/project", response_model=Public, status_code=201)
def project(payload: Internal) -> Internal:
    return payload

class Computed(BaseModel):
    total: int
    label: str

PublicResult = Computed

@app.get("/computed/{units}")
def computed(units: int, label: str) -> Computed:
    if units < 0:
        raise RequestError(409, detail="negative units")
    return PublicResult(label=label, total=units + 3)
"""

CASES = (
    (
        ("GET", "/scalar/2?flag=yes&rate=1.25", b""),
        ("GET", "/scalar/1?flag=off&rate=-2.5", b""),
        ("GET", "/scalar/no?flag=nope&rate=bad", b""),
    ),
    (
        ("POST", "/parcel", '{"piece":{"label":"café","note":"한글"},"quantities":[2,4],'
         '"weights":[0.5,1.25],"flags":[true],"labels":["","한🌊글"]}'.encode()),
        ("POST", "/parcel", b'{"piece":{"label":"parcel","note":null},"quantities":[-4]}'),
        ("POST", "/parcel", b'{"piece":{"label":"x"},"quantities":[8]}'),
        ("POST", "/parcel", b'{"piece":{"label":""},"quantities":[9,"bad"]}'),
        ("POST", "/parcel", b'{"piece":{"label":"ok"},"quantities":[]}'),
    ),
    (("DELETE", "/empty", b""),),
    (("POST", "/project", '{"count":3,"token":"hidden","piece":{"label":"한🌊글"}}'.encode()),),
    (
        ("GET", "/computed/8?label=%ED%95%9C%EA%B8%80", b""),
        ("GET", "/computed/-1?label=skip", b""),
    ),
)

JSON_HEADERS = ((b"content-type", b"application/json"),)

DEPENDENCIES = """\
from typing import Annotated
from fastapi import Depends, FastAPI
from dependencies import visit as first_visit
from alternate import visit as same_name_elsewhere

app = FastAPI()

@app.get("/bypass-first")
async def bypass_first(
    first: Annotated[int, Depends(first_visit, use_cache=False)],
    bypass: Annotated[int, Depends(first_visit, use_cache=False)],
    cached: Annotated[int, Depends(first_visit)],
) -> int:
    return first * 100 + bypass * 10 + cached

async def parent(child: Annotated[int, Depends(first_visit, use_cache=False)]) -> int:
    return child

@app.get("/nested")
async def nested(
    a: Annotated[int, Depends(parent)],
    b: Annotated[int, Depends(parent)],
    cached: Annotated[int, Depends(first_visit)],
    latest: Annotated[int, Depends(first_visit, use_cache=False)],
    other: Annotated[int, Depends(same_name_elsewhere)],
) -> int:
    return a * 10000 + b * 1000 + cached * 100 + latest * 10 + other

async def inspect_capture(label: str) -> int:
    return len(label)

@app.get("/captured/{label}")
async def captured(value: Annotated[int, Depends(inspect_capture)]) -> int:
    return value

async def checked_divide(label: str) -> int:
    return 10 // (len(label) - 1)

@app.get("/raise/{label}")
async def dependency_error(value: Annotated[int, Depends(checked_divide)]) -> int:
    return value
"""

SCOPED_STATE = """\
from fastapi import APIRouter, FastAPI, Request

router = APIRouter()
ledger = {"visits": 0}

def create_app() -> FastAPI:
    app = FastAPI()
    app.state.inventory = {"units": 5}
    app.include_router(router)
    return app

@router.post("/decrement/{amount}")
def decrement(request: Request, amount: int) -> int:
    inventory = request.app.state.inventory
    previous = inventory["units"]
    inventory["units"] = previous - amount
    count = ledger["visits"] + 1
    ledger["visits"] = count
    return previous * 10 + count
"""


def exercise_state(compiler, root):
    write(root, {"main.py": SCOPED_STATE})
    analyzer, graph = service_analyzer(root, "main", "create_app")
    status = run_inspector(root, "main:create_app", emit="service-plan",
                           service_settings={"concurrency": "sequential"})
    assert status.returncode == 0, status.stderr
    plan = json.loads(status.stdout)
    assert plan["concurrency"] == "sequential"
    invalid = run_inspector(root, "main:create_app", emit="service-plan",
                            service_settings={"concurrency": "unknown"})
    assert invalid.returncode == 2 and "service.concurrency" in invalid.stderr
    source = load_reference(root / "main.py", "_service_scoped_state_reference")
    apps = [source.create_app(), source.create_app()]
    expected = (51, 52, 43, 34)
    requests = []
    for index, amount in enumerate((1, 2, 1, 1)):
        target = f"/decrement/{amount}"
        path = graph.match("POST", target).parameters
        requests.append({"path": path, "query": [], "headers": [], "body": []})
        status, _, wire = asyncio.run(asgi_response(apps[index % 2], "POST", target, b"", ()))
        assert status == 200 and json.loads(wire) == expected[index]
    rejected = subprocess.run(
        [str(compiler), "service-probe", "0"],
        input=json.dumps(compiler_input(graph, analyzer)) + "\n" + json.dumps(requests),
        capture_output=True, encoding="utf-8", check=False,
    )
    assert rejected.returncode != 0 and "sync_equivalence" in rejected.stderr, rejected
    result = subprocess.run(
        [str(compiler), "service-probe", "0", "--two-apps", "--sweep-state"],
        input=json.dumps(plan) + "\n" + json.dumps(requests),
        capture_output=True, encoding="utf-8", check=False,
    )
    assert result.returncode == 0, result.stderr
    proofs = json.loads(result.stdout)
    assert proofs[0]["startup_failures"] >= 4, proofs
    for proof, value in zip(proofs, expected, strict=True):
        assert (proof["status"], proof["calls"], proof["value"]) == (0, 1, value), proof
    print("Native shared state: 4/4 CPython comparisons with isolated applications and one module")
    print(f"Native state initialization: {proofs[0]['startup_failures']} clean rollback paths")


def exercise_dependencies(compiler, root):
    import sys

    write(root, {
        "main.py": DEPENDENCIES,
        "dependencies.py": (INVENTORY / "dependencies.py").read_text(encoding="utf-8"),
        "alternate.py": "async def visit() -> int:\n    return 7\n",
    })
    analyzer, graph = service_analyzer(root, "main", "app")
    plan = compiler_input(graph, analyzer)
    sys.path.insert(0, str(root))
    try:
        app = load_reference(root / "main.py", "_service_dependency_handoff_reference").app
    finally:
        sys.path.pop(0)
        for module in ("dependencies", "alternate"):
            sys.modules.pop(module, None)
    cases = (("/bypass-first", 121), ("/nested", 11137), ("/captured/a%20b", 3))
    for index, (path, expected) in enumerate(cases):
        match = graph.match("GET", path)
        assert match.route == graph.routes[index]
        request = {"path": match.parameters, "query": [], "headers": [], "body": []}
        result = subprocess.run(
            [str(compiler), "service-probe", str(index)],
            input=json.dumps(plan) + "\n" + json.dumps([request, request]),
            capture_output=True, encoding="utf-8", check=False,
        )
        assert result.returncode == 0, result.stderr
        for proof in json.loads(result.stdout):
            status, _, wire = asyncio.run(asgi_response(app, "GET", path, b"", ()))
            assert status == 200 and json.loads(wire) == expected
            assert (proof["status"], proof["calls"], proof["value"]) == (0, 1, expected), proof
    print("Native dependency handoff: 6/6 CPython comparisons with request caches and path capture")
    target = "/raise/a"
    request = {"path": graph.match("GET", target).parameters, "query": [], "headers": [], "body": []}
    result = subprocess.run(
        [str(compiler), "service-probe", "3"],
        input=json.dumps(plan) + "\n" + json.dumps([request]),
        capture_output=True, encoding="utf-8", check=False,
    )
    assert result.returncode == 0, result.stderr
    try:
        asyncio.run(asgi_response(app, "GET", target, b"", ()))
    except ZeroDivisionError:
        pass
    else:
        raise AssertionError("CPython did not propagate the dependency error")
    proof, = json.loads(result.stdout)
    assert proof["status"] != 0 and proof["calls"] == 0, proof
    print("Native dependency failure: original arithmetic exception skips the endpoint")


def exercise(compiler, root):
    write(root, {"main.py": SOURCE})
    analyzer, graph = service_analyzer(root, "main", "app")
    plan = compiler_input(graph, analyzer)
    app = load_reference(root / "main.py", "_service_handoff_reference").app
    total = 0
    injections = 0
    for index, cases in enumerate(CASES):
        route = graph.routes[index]
        requests = []
        for method, target, body in cases:
            match = graph.match(method, target)
            assert match.route == route and match.status is None
            requests.append({
                "path": match.parameters,
                "query": list(target.partition("?")[2].encode("ascii")),
                "headers": [(list(key), list(value)) for key, value in JSON_HEADERS],
                "body": list(body),
            })
        input_data = json.dumps(plan) + "\n" + json.dumps(requests)
        result = subprocess.run(
            [str(compiler), "service-probe", str(index), "--sweep-allocations"],
            input=input_data, capture_output=True, encoding="utf-8", check=False,
        )
        assert result.returncode == 0, result.stderr
        for (method, target, body), proof in zip(cases, json.loads(result.stdout), strict=True):
            status, headers, wire = asyncio.run(asgi_response(app, method, target, body, JSON_HEADERS))
            headers = dict(headers)
            assert proof["response"] == {
                "status": status,
                "content_type": headers[b"content-type"].decode() if b"content-type" in headers else None,
                "content_length": int(headers[b"content-length"]) if b"content-length" in headers else None,
                "body": list(wire),
            }, (target, proof["response"], headers, wire)
            response = json.loads(wire) if wire else None
            if status == 422:
                assert proof["calls"] == 0 and proof["rejection"]["status"] == 422, proof
                expected = [
                    {key: issue.get(key) for key in ("loc", "input", "ctx")}
                    | {"code": issue["type"]} for issue in response["detail"]
                ]
                assert proof["rejection"]["issues"] == expected, (proof, expected)
            elif status == 409:
                assert proof["status"] != 0 and proof["calls"] == 1, proof
                assert proof["allocations"] == 0 and proof["injected"] == [], proof
            else:
                assert status in (200, 201, 204) and proof["status"] == 0, (status, proof)
                assert proof["calls"] == 1 and proof["value"] == response, (proof, response)
                failed = proof["injected"]
                assert len(failed) == proof["allocations"], proof
                if route.path in {"/parcel", "/project"}:
                    assert len(failed) >= 4 and sum(row["calls"] == 0 for row in failed) >= 4, proof
                elif route.path == "/computed/{units}":
                    assert failed and all(row["calls"] == 1 for row in failed), proof
                else:
                    assert not failed, proof
                assert all(row["status"] == 8 and row["calls"] in (0, 1) for row in failed), proof
                injections += len(failed)
            total += 1
    print(f"AOT handoff: {total}/{sum(map(len, CASES))} CPython comparisons")
    print(f"Generated Native allocation sweep: {injections}/{injections} clean failure paths")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--compiler", type=Path, required=True)
    parser.add_argument("--external", type=Path)
    parser.add_argument("--tcp", action="store_true")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as temporary:
        exercise(args.compiler.resolve(), Path(temporary))
    with tempfile.TemporaryDirectory() as temporary:
        exercise_dependencies(args.compiler.resolve(), Path(temporary))
    with tempfile.TemporaryDirectory() as temporary:
        exercise_state(args.compiler.resolve(), Path(temporary))
    compare_catalog_routes(args.compiler.resolve(), tcp=args.tcp)
    compare_inventory_lookup(args.compiler.resolve(), tcp=args.tcp)
    if args.external is not None:
        compare_external(args.compiler.resolve(), args.external.resolve(), tcp=args.tcp)


def compare_catalog_routes(compiler, *, tcp=False):
    root = FIXTURES / "a8a"
    analyzer, graph = service_analyzer(root, "main", "create_catalog")
    plan = compiler_input(graph, analyzer, concurrency="sequential")
    saved = {name: sys.modules.pop(name, None) for name in ("models", "routes")}
    sys.path.insert(0, str(root))
    try:
        app = load_reference(root / "main.py", "_native_catalog_reference").create_catalog()
        cases = [(method, "/api/v1/cards/missing", 404) for method in ("GET", "PUT", "DELETE")]
        cases.append(("GET", "/api/v1/cards/summary", 200))
        for method, target, expected in cases:
            body = b'{"details":{"label":"Missing"},"tags":["sample"]}' if method == "PUT" else b""
            route = graph.match(method, target)
            request = {
                "path": route.parameters, "query": [],
                "headers": [(list(key), list(value)) for key, value in JSON_HEADERS],
                "body": list(body),
            }
            result = subprocess.run(
                [str(compiler), "service-probe", str(graph.routes.index(route.route))],
                input=json.dumps(plan) + "\n" + json.dumps([request]),
                capture_output=True, encoding="utf-8", check=False,
            )
            assert result.returncode == 0, (method, result.stderr)
            proof, = json.loads(result.stdout)
            status, _, wire = asyncio.run(asgi_response(app, method, target, body, JSON_HEADERS))
            assert status == expected and proof["calls"] == 1, (method, proof)
            assert (proof["response"]["status"], bytes(proof["response"]["body"])) == (status, wire)
        target = "/api/v1/cards/new"
        match = graph.match("POST", target)
        body = '{"details":{"label":"새 카드"},"count":2,"tags":["new"]}'.encode()
        request = {
            "path": match.parameters, "query": [],
            "headers": [(list(key), list(value)) for key, value in JSON_HEADERS],
            "body": list(body),
        }
        result = subprocess.run(
            [str(compiler), "service-probe", str(graph.routes.index(match.route))],
            input=json.dumps(plan) + "\n" + json.dumps([request, request]),
            capture_output=True, encoding="utf-8", check=False,
        )
        assert result.returncode == 0, result.stderr
        for proof, expected in zip(json.loads(result.stdout), (201, 409), strict=True):
            status, _, wire = asyncio.run(asgi_response(app, "POST", target, body, JSON_HEADERS))
            assert status == expected and proof["calls"] == 1, proof
            assert (proof["response"]["status"], bytes(proof["response"]["body"])) == (status, wire)
        app = load_reference(root / "main.py", "_native_shared_catalog_reference").create_catalog()
        shared_cases = [
            ("POST", target, body, 201),
            ("GET", target, b"", 200),
            ("PUT", target, b'{"details":{"label":"Updated"},"count":7}', 200),
            ("GET", target, b"", 200),
            ("DELETE", target, b"", 204),
            ("GET", target, b"", 404),
            ("GET", "/api/v1/cards/summary", b"", 200),
        ]
        compare_multi_routes(compiler, graph, plan, app, shared_cases)
        if tcp:
            app = load_reference(root / "main.py", "_tcp_catalog_reference").create_catalog()
            compare_tcp_routes(compiler, plan, app, shared_cases + [
                ("PATCH", target, b"", 405),
                ("GET", "/missing", b"", 404),
                ("GET", "/api/v1/cards/summary/?q=x", b"", 307),
            ])
    finally:
        sys.path.pop(0)
        for name, module in saved.items():
            sys.modules.pop(name, None)
            if module is not None:
                sys.modules[name] = module
    print("Unmodified A8-A: 6/6 isolated response bytes and 7/7 shared-state calls matched")


def compare_inventory_lookup(compiler, *, tcp=False):
    package = types.ModuleType("_native_inventory_reference")
    package.__path__ = [str(INVENTORY)]
    sys.modules[package.__name__] = package
    try:
        module = load_reference(INVENTORY / "app.py", f"{package.__name__}.app")
        app = module.create_app()
        analyzer, graph = service_analyzer(INVENTORY, "app", "create_app")
        plan = compiler_input(graph, analyzer)
        targets = ("/stock/notebook", "/stock/missing", "/stock/notebook")
        matches = [graph.match("GET", target) for target in targets]
        route = graph.routes.index(matches[0].route)
        requests = [
            {"path": match.parameters, "query": [], "headers": [], "body": []}
            for match in matches
        ]
        result = subprocess.run(
            [str(compiler), "service-probe", str(route)],
            input=json.dumps(plan) + "\n" + json.dumps(requests),
            capture_output=True, encoding="utf-8", check=False,
        )
        assert result.returncode == 0, result.stderr
        for target, proof, expected in zip(targets, json.loads(result.stdout), (200, 404, 200), strict=True):
            status, _, body = asyncio.run(asgi_response(app, "GET", target))
            assert status == expected
            assert proof["calls"] == int(status == 200), (target, proof)
            actual = proof["response"]["status"], bytes(proof["response"]["body"])
            assert actual == (status, body), (target, actual, status, body)
        target = "/reservations"
        match = graph.match("POST", target)
        body = b'{"sku":"notebook","units":2}'
        request = {
            "path": match.parameters, "query": [],
            "headers": [(list(key), list(value)) for key, value in JSON_HEADERS],
            "body": list(body),
        }
        result = subprocess.run(
            [str(compiler), "service-probe", str(graph.routes.index(match.route))],
            input=json.dumps(plan) + "\n" + json.dumps([request] * 3),
            capture_output=True, encoding="utf-8", check=False,
        )
        assert result.returncode == 0, result.stderr
        for proof, expected in zip(json.loads(result.stdout), (201, 201, 409), strict=True):
            status, _, wire = asyncio.run(asgi_response(app, "POST", target, body, JSON_HEADERS))
            assert status == expected and proof["calls"] == 1
            actual = proof["response"]["status"], bytes(proof["response"]["body"])
            assert actual == (status, wire), (target, actual, status, wire)
        assert app.state.inventory["notebook"] == 1
        compare_multi_routes(compiler, graph, plan, module.create_app(), [
            ("GET", "/stock/notebook", b"", 200),
            ("POST", target, body, 201),
            ("POST", target, body, 201),
            ("POST", target, body, 409),
            ("GET", "/stock/notebook", b"", 200),
        ])
        if tcp:
            with tcp_probe(compiler, plan, 4) as port:
                with ThreadPoolExecutor(max_workers=3) as requests:
                    futures = [requests.submit(tcp_request, port, "POST", target, body) for _ in range(3)]
                    outcomes = [future.result() for future in futures]
                assert sorted(status for status, _, _ in outcomes) == [201, 201, 409], outcomes
                status, _, wire = tcp_request(port, "GET", "/stock/notebook", b"")
                assert status == 200 and json.loads(wire) == {"sku": "notebook", "available": 1}
            print("A7-B TCP concurrent reservations: 2 accepted, 1 conflict, final stock 1")
    finally:
        for name in tuple(sys.modules):
            if name == package.__name__ or name.startswith(package.__name__ + "."):
                del sys.modules[name]
    print("Unmodified A7-B: 6/6 isolated response bytes and 5/5 shared-state calls matched")


def compare_external(compiler, root, *, tcp=False):
    analyzer, graph = service_analyzer(root, "main", "app")
    plan = compiler_input(graph, analyzer, concurrency="sequential")
    saved = sys.modules.pop("models", None)
    sys.path.insert(0, str(root))
    try:
        app = load_reference(root / "main.py", "_native_external_reference").app
        cases = (
            ("GET", (("/", b""),)),
            ("GET", (("/products/", b""),)),
            ("GET", (("/products/1", b""), ("/products/999", b""))),
            ("POST", (
                ("/products/", b'{"id":9,"name":"Notebook","description":"Lined","price":3.25,"quantity":12}'),
                ("/products/", br'{"id":10,"name":"Quote","description":"Line\u000afeed","price":1e-7,"quantity":0}'),
            )),
        )
        for method, paths in cases:
            matches = [graph.match(method, target) for target, _ in paths]
            requests = [
                {
                    "path": match.parameters, "query": [],
                    "headers": [(list(key), list(value)) for key, value in JSON_HEADERS],
                    "body": list(body),
                }
                for match, (_, body) in zip(matches, paths, strict=True)
            ]
            result = subprocess.run(
                [str(compiler), "service-probe", str(graph.routes.index(matches[0].route))],
                input=json.dumps(plan) + "\n" + json.dumps(requests),
                capture_output=True, encoding="utf-8", check=False,
            )
            assert result.returncode == 0, (method, paths, result.stderr)
            for (target, body), proof in zip(paths, json.loads(result.stdout), strict=True):
                status, _, wire = asyncio.run(asgi_response(app, method, target, body, JSON_HEADERS))
                actual = proof["response"]["status"], bytes(proof["response"]["body"])
                assert proof["calls"] == 1 and actual == (status, wire), (method, target, actual, status, wire)
        app = load_reference(root / "main.py", "_native_shared_external_reference").app
        shared_cases = [
            ("GET", "/products/9", b"", 200),
            ("POST", "/products/", cases[-1][1][0][1], 200),
            ("GET", "/products/9", b"", 200),
            ("GET", "/products/", b"", 200),
        ]
        compare_multi_routes(compiler, graph, plan, app, shared_cases)
        if tcp:
            app = load_reference(root / "main.py", "_tcp_external_reference").app
            compare_tcp_routes(compiler, plan, app, [
                ("GET", "/", b"", 200),
                ("GET", "/products", b"", 307),
            ] + shared_cases)
    finally:
        sys.path.pop(0)
        sys.modules.pop("models", None)
        if saved is not None:
            sys.modules["models"] = saved
    print("Pinned unmodified A8-B: 6/6 isolated response bytes and 4/4 shared-state calls matched")


def compare_multi_routes(compiler, graph, plan, app, cases):
    requests = []
    for method, target, body, _ in cases:
        match = graph.match(method, target)
        requests.append({
            "route": graph.routes.index(match.route),
            "request": {
                "path": match.parameters, "query": list(target.partition("?")[2].encode("ascii")),
                "headers": [(list(key), list(value)) for key, value in JSON_HEADERS],
                "body": list(body),
            },
        })
    result = subprocess.run(
        [str(compiler), "service-multi-probe"], input=json.dumps(plan) + "\n" + json.dumps(requests),
        capture_output=True, encoding="utf-8", check=False,
    )
    assert result.returncode == 0, result.stderr
    for (method, target, body, expected), proof in zip(cases, json.loads(result.stdout), strict=True):
        status, headers, wire = asyncio.run(asgi_response(app, method, target, body, JSON_HEADERS))
        assert status == expected and proof["calls"] == 1, (method, target, proof)
        assert (proof["response"]["status"], bytes(proof["response"]["body"])) == (status, wire)
        assert proof["response"]["content_type"] == dict(headers).get(b"content-type", b"").decode()


@contextmanager
def tcp_probe(compiler, plan, requests):
    with tempfile.TemporaryFile() as log:
        with subprocess.Popen(
            [str(compiler), "service-tcp-probe", "0", str(requests)],
            stdin=subprocess.PIPE, stderr=log, stdout=subprocess.DEVNULL,
        ) as process:
            try:
                process.stdin.write(json.dumps(plan).encode())
                process.stdin.close()
                port = None
                for _ in range(500):
                    log.seek(0)
                    for line in log.read().decode().splitlines():
                        if line.startswith("service TCP probe listening "):
                            port = int(line.rsplit(":", 1)[1])
                    if port is not None or process.poll() is not None:
                        break
                    time.sleep(0.025)
                if port is None:
                    log.seek(0)
                    raise AssertionError(log.read().decode())
                yield port
                status = process.wait(timeout=10)
                log.seek(0)
                assert status == 0, log.read().decode()
            finally:
                if process.poll() is None:
                    process.terminate()


def tcp_request(port, method, target, body):
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=3)
    try:
        connection.request(method, target, body=body, headers={
            "Host": "testserver", "Content-Type": "application/json", "Connection": "close",
        })
        response = connection.getresponse()
        headers = {key.lower(): value for key, value in response.getheaders()}
        return response.status, headers, response.read()
    finally:
        connection.close()


def compare_tcp_routes(compiler, plan, app, cases):
    with tcp_probe(compiler, plan, len(cases)) as port:
        for method, target, body, expected in cases:
            status, headers, wire = tcp_request(port, method, target, body)
            oracle_status, oracle_headers, oracle_wire = asyncio.run(asgi_response(
                app, method, target, body, JSON_HEADERS + ((b"host", b"testserver"),),
            ))
            assert status == oracle_status == expected and wire == oracle_wire, (
                method, target, status, wire, oracle_status, oracle_wire,
            )
            oracle_headers = {key.decode(): value.decode() for key, value in oracle_headers}
            for key in ("content-type", "content-length", "allow", "location"):
                assert headers.get(key) == oracle_headers.get(key), (method, target, key, headers, oracle_headers)
    print(f"{plan['entry']}: {len(cases)}/{len(cases)} shared transport TCP responses matched")


if __name__ == "__main__":
    main()
