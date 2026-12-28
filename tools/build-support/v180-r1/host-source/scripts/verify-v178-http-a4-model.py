"""Compare the selected response schema byte-for-byte over loopback TCP."""

import argparse
from pathlib import Path
import json
import runpy
import sys


HEADERS = runpy.run_path(str(Path(__file__).with_name("verify-v178-http-a4-headers.py")))


def main():
    if len(sys.argv) > 1 and sys.argv[1] == "--serve":
        HEADERS["CONTEXT"]["serve"](Path(sys.argv[2]), int(sys.argv[3]))
        return
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("native", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--response-error", action="store_true")
    args = parser.parse_args()
    args.out.mkdir(parents=True)
    replies = {}
    for label, command in (("cpython", [sys.executable, "-u", __file__, "--serve", str(args.source)]),
                           ("native", [str(args.native.resolve())])):
        log = args.out / f"{label}.log"
        with HEADERS["SERVER"](command, log) as port:
            replies[label] = [HEADERS["request"](port, method, path) for method, path in
                              (("GET", "/public"), ("GET", "/public?x=1"), ("POST", "/public"), ("GET", "/missing"))]
        assert not any(marker in log.read_text() for marker in (
            "AddressSanitizer", "LeakSanitizer", "UndefinedBehaviorSanitizer", "runtime error:",
        )), log.read_text()
    (args.out / "tcp.json").write_text(json.dumps(replies, ensure_ascii=False, indent=2) + "\n")
    assert replies["cpython"] == replies["native"], replies
    if args.response_error:
        assert [response["status"] for response in replies["native"]] == [500, 500, 405, 404]
        assert all(response["middleware"] is None for response in replies["native"][:2])
        print("4 TCP replies matched, including pre-publication response-model validation errors")
        return
    assert [response["status"] for response in replies["native"]] == [200, 200, 405, 404]
    public = json.loads(bytes.fromhex(replies["native"][0]["body_hex"]))
    assert list(public) == ["displayName", "active", "details", "optional_count"] and list(public["details"]) == [
        "displayLabel", "note",
    ], public
    print("4 TCP replies matched, including aliases, defaults, optionals, filters and field order")


if __name__ == "__main__":
    main()
