"""Compare binary response bytes and ordered repeatable headers over TCP."""

import argparse
from contextlib import closing
from http.client import HTTPConnection
import json
from pathlib import Path
import runpy
import sys


CONTEXT = runpy.run_path(str(Path(__file__).with_name("verify-v178-http-a3-context.py")))
SERVER = CONTEXT["SERVER"]


def request(port, method, path):
    with closing(HTTPConnection("127.0.0.1", port, timeout=5)) as client:
        client.request(method, path, headers={"Connection": "close"})
        reply = client.getresponse()
        return {
            "status": reply.status,
            "content_type": reply.getheader("Content-Type"),
            "content_length": reply.getheader("Content-Length"),
            "middleware": reply.getheader("x-reference-framework"),
            "allow": reply.getheader("Allow"),
            "cookies": reply.headers.get_all("Set-Cookie", []),
            "body_hex": reply.read().hex(),
        }


def main():
    if len(sys.argv) > 1 and sys.argv[1] == "--serve":
        CONTEXT["serve"](Path(sys.argv[2]), int(sys.argv[3]))
        return
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("native", type=Path)
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args()
    args.out.mkdir(parents=True)
    cases = [("GET", "/headers"), ("GET", "/headers?ignored=1"),
             ("POST", "/headers"), ("GET", "/missing")]
    profiles = {}
    for label, command in (
        ("cpython", [sys.executable, "-u", __file__, "--serve", str(args.source)]),
        ("native", [str(args.native.resolve())]),
    ):
        log = args.out / f"{label}.log"
        with SERVER(command, log) as port:
            profiles[label] = [request(port, *case) for case in cases]
        assert not any(marker in log.read_text() for marker in (
            "AddressSanitizer", "LeakSanitizer", "UndefinedBehaviorSanitizer", "runtime error:",
        )), log.read_text()
    (args.out / "tcp.json").write_text(json.dumps(profiles, indent=2) + "\n")
    assert profiles["cpython"] == profiles["native"], profiles
    assert [reply["status"] for reply in profiles["native"]] == [200, 200, 405, 404]
    assert len(profiles["native"][0]["cookies"]) == 2
    print("4 TCP replies matched, including binary bytes and ordered duplicate Set-Cookie")


if __name__ == "__main__":
    main()
