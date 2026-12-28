"""Compare concurrent lookup and dependency requests in the integrated A7-A server."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from http.client import HTTPConnection
import json
from pathlib import Path
import runpy
import sys


CONTEXT = runpy.run_path(str(Path(__file__).with_name("verify-v178-http-a3-context.py")))
CASES = [
    ("GET", "/v1/lookup/7", {}),
    ("GET", "/v1/lookup/%37", {"Cookie": 'other=x; session="cooked"', "x-example": "value"}),
    ("GET", "/v1/lookup/7?count=2&count=%33", {"Cookie": "session=", "x-example": ""}),
    ("GET", "/v1/lookup/7?count=0", {}),
    ("GET", "/v1/lookup/7?count=abc", {}),
    ("GET", "/v1/lookup/%2537?count=0", {}),
    ("POST", "/v1/lookup/7", {}),
    ("GET", "/dependencies", {}),
    ("POST", "/dependencies", {}),
]


def request(port, case):
    method, path, headers = case
    with closing(HTTPConnection("127.0.0.1", port, timeout=5)) as client:
        client.request(method, path, headers=headers)
        reply = client.getresponse()
        return [reply.status, reply.getheader("Content-Type"), reply.getheader("x-reference-framework"),
                reply.getheader("Allow"), json.loads(reply.read())]


def main():
    if sys.argv[1:2] == ["--serve"]:
        CONTEXT["serve"](Path(sys.argv[2]), int(sys.argv[3]))
        return
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("native", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    args.out.mkdir(parents=True)
    cases = CASES + [CASES[-2]] * 12
    outputs = {}
    for mode, command in (
        ("cpython", [sys.executable, "-u", __file__, "--serve", str(args.source)]),
        ("native", [str(args.native.resolve())]),
    ):
        with CONTEXT["SERVER"](command, args.out / f"{mode}.log") as port:
            with ThreadPoolExecutor(max_workers=8) as pool:
                outputs[mode] = list(pool.map(lambda case: request(port, case), cases))
    (args.out / "tcp.json").write_text(json.dumps(outputs, indent=2) + "\n")
    assert outputs["cpython"] == outputs["native"], [
        (case, reference, native) for case, reference, native
        in zip(cases, outputs["cpython"], outputs["native"]) if reference != native
    ]
    assert all(row[-1] == {"first": 1, "second": 1, "third": 2} for row in outputs["native"][-12:])
    print(f"{len(cases)}/{len(cases)} lookup and dependency TCP replies matched")


if __name__ == "__main__":
    main()
