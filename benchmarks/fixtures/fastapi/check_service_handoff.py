"""Run the generated synchronous service ELF against the CPython endpoints."""

import argparse
import asyncio
import json
from pathlib import Path
import subprocess
import tempfile

from check_model_schema import load_reference
from check_route_graph import write
from oracle import asgi_response
from route_graph import service_analyzer
from service_ir import compiler_input


SOURCE = """\
from fastapi import FastAPI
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
    if note is None:
        return total
    return total + len(note)
"""

CASES = (
    (
        ("GET", "/scalar/2?flag=yes&rate=1.25", b""),
        ("GET", "/scalar/1?flag=off&rate=-2.5", b""),
        ("GET", "/scalar/no?flag=nope&rate=bad", b""),
    ),
    (
        ("POST", "/parcel", '{"piece":{"label":"café","note":"한글"},"quantities":[2,4],'
         '"weights":[0.5,1.25],"flags":[true]}'.encode()),
        ("POST", "/parcel", b'{"piece":{"label":"parcel","note":null},"quantities":[-4]}'),
        ("POST", "/parcel", b'{"piece":{"label":"x"},"quantities":[8]}'),
        ("POST", "/parcel", b'{"piece":{"label":""},"quantities":[9,"bad"]}'),
        ("POST", "/parcel", b'{"piece":{"label":"ok"},"quantities":[]}'),
    ),
)

JSON_HEADERS = ((b"content-type", b"application/json"),)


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
            status, _, wire = asyncio.run(asgi_response(app, method, target, body, JSON_HEADERS))
            response = json.loads(wire)
            if status == 422:
                assert proof["calls"] == 0 and proof["rejection"]["status"] == 422, proof
                expected = [
                    {key: issue.get(key) for key in ("loc", "input", "ctx")}
                    | {"code": issue["type"]} for issue in response["detail"]
                ]
                assert proof["rejection"]["issues"] == expected, (proof, expected)
            else:
                assert status == 200 and proof["status"] == 0, (status, proof)
                assert proof["calls"] == 1 and proof["value"] == response, (proof, response)
                failed = proof["injected"]
                assert len(failed) == proof["allocations"], proof
                if index == 1:
                    assert len(failed) >= 4 and sum(row["calls"] == 0 for row in failed) >= 4, proof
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
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as temporary:
        exercise(args.compiler.resolve(), Path(temporary))


if __name__ == "__main__":
    main()
