"""Compare the reference authorization dependency and routed results over TCP."""

import argparse
from contextlib import closing
from http.client import HTTPConnection
import json
from pathlib import Path
import runpy
import sys


CONTEXT = runpy.run_path(str(Path(__file__).with_name("verify-v178-http-a3-context.py")))
SERVER = CONTEXT["SERVER"]

CASES = [
    ("missing", None), ("wrong_scheme", "Basic sample"), ("missing_token", "Bearer"),
    ("unknown", "Bearer unknown"), ("scope_denied", "Bearer guest-token"),
    ("allowed", "bEaReR reader-token"), ("allowed_again", "Bearer reader-token"),
]


def request(port, path, auth):
    with closing(HTTPConnection("127.0.0.1", port, timeout=5)) as client:
        headers = {} if auth is None else {"Authorization": auth}
        client.request("GET", path, headers=headers)
        reply = client.getresponse()
        return {"status": reply.status, "challenge": reply.getheader("WWW-Authenticate"),
                "type": reply.getheader("Content-Type"), "middleware": reply.getheader("x-reference-framework"),
                "body": reply.read().decode()}


def main():
    if len(sys.argv) > 1 and sys.argv[1] == "--serve":
        CONTEXT["serve"](Path(sys.argv[2]), int(sys.argv[3]))
        return
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("native", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--variant", action="store_true")
    args = parser.parse_args()
    args.out.mkdir(parents=True)
    outputs = {}
    for label, command in (
        ("cpython", [sys.executable, "-u", __file__, "--serve", str(args.source)]),
        ("native", [str(args.native.resolve())]),
    ):
        with SERVER(command, args.out / f"{label}.log") as port:
            outputs[label] = {case: request(port, "/protected", auth) for case, auth in CASES}
    (args.out / "tcp.json").write_text(json.dumps(outputs, indent=2) + "\n")
    assert outputs["cpython"] == outputs["native"], outputs
    if not args.variant:
        assert [reply["status"] for reply in outputs["native"].values()] == [401, 401, 401, 401, 403, 200, 200]
        assert [reply["challenge"] for reply in outputs["native"].values()] == ["Bearer"] * 4 + [None] * 3
    print("7 protected TCP replies matched the registered source dependency")


if __name__ == "__main__":
    main()
