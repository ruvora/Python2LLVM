"""Capture or compare the frozen acceptance corpus over HTTP/1.1."""

import argparse
import difflib
import http.client
import json
from pathlib import Path
import socket
import time


PORT = 18080
CASE_FILE = Path(__file__).with_name("requests.json")
HEADERS = ("allow", "content-length", "content-type", "location")


def wait_for_server(port):
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=0.25):
                return
        except OSError:
            time.sleep(0.05)
    raise TimeoutError(f"server did not bind port {port}")


def request(case, port):
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
    try:
        headers = {"Host": f"127.0.0.1:{PORT}", "Connection": "close"}
        body = case.get("body")
        if body is not None:
            body = body.encode("utf-8")
            headers["Content-Type"] = "application/json"
        connection.request(case["method"], case["path"], body=body, headers=headers)
        response = connection.getresponse()
        return {
            "id": case["id"],
            "status": response.status,
            "headers": {
                name: response.getheader(name) for name in HEADERS
                if response.getheader(name) is not None
            },
            "body": response.read().decode("utf-8", errors="strict"),
        }
    finally:
        connection.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, default=PORT)
    parser.add_argument("--expect", type=Path)
    args = parser.parse_args()
    wait_for_server(args.port)
    cases = json.loads(CASE_FILE.read_text(encoding="utf-8"))
    output = json.dumps([request(case, args.port) for case in cases], indent=2, ensure_ascii=False) + "\n"
    if args.expect is None:
        print(output, end="")
        return
    expected = args.expect.read_text(encoding="utf-8")
    if expected != output:
        parser.exit(
            1,
            "".join(difflib.unified_diff(expected.splitlines(True), output.splitlines(True),
                                         fromfile=str(args.expect), tofile="TCP response")),
        )
    print(f"{len(cases)}/{len(cases)} TCP responses matched")


if __name__ == "__main__":
    main()
