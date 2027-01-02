"""Capture the unchanged CWeather backend over real TCP and a local TLS provider."""

import argparse
from contextlib import contextmanager
from hashlib import file_digest
from http.client import HTTPConnection
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import ssl
import subprocess
import tempfile
from threading import Thread
from urllib.parse import parse_qs, urlsplit
from unittest.mock import patch

from check_service_integration import cpython_server


ORIGIN = "https://weather.example"
SUPPORTED_HEADERS = ("content-type", "access-control-allow-origin", "access-control-allow-credentials",
                     "access-control-allow-headers", "access-control-allow-methods",
                     "access-control-max-age", "vary")
REFERENCE_JSON = {"location": {"name": "Seoul"}, "current": {"temp_c": 21.5}, "ok": True}
UPSTREAM_TOKEN = "cweather-fixture-key"
CASES = (
    ("root", "GET", "/", {}),
    ("preflight-allowed", "OPTIONS", "/weather", {
        "Origin": ORIGIN, "Access-Control-Request-Method": "GET", "Access-Control-Request-Headers": "x-example",
    }),
    ("preflight-rejected", "OPTIONS", "/weather", {
        "Origin": "https://other.example", "Access-Control-Request-Method": "GET",
    }),
    ("success", "GET", "/weather?city=Seoul", {"Origin": ORIGIN}),
    ("upstream-error", "GET", "/weather?city=Quota", {}),
    ("validation-error", "GET", "/weather", {}),
)


def digest(path):
    with path.open("rb") as source:
        return file_digest(source, "sha256").hexdigest()


@contextmanager
def provider(work):
    cert, key = work / "provider.pem", work / "provider.key"
    subprocess.run(
        ["openssl", "req", "-x509", "-newkey", "rsa:2048", "-noenc", "-days", "1",
         "-subj", "/CN=127.0.0.1", "-addext", "subjectAltName=IP:127.0.0.1",
         "-keyout", str(key), "-out", str(cert)],
        check=True, capture_output=True,
    )
    records = []

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            path = urlsplit(self.path)
            query = parse_qs(path.query)
            records.append({"method": self.command, "path": path.path, "query": query})
            limited = query.get("q") == ["Quota"]
            payload = {"error": "fixture rate limit"} if limited else REFERENCE_JSON
            body = json.dumps(payload).encode()
            self.send_response(429 if limited else 200)
            self.send_header("content-type", "application/json")
            self.send_header("content-length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *args):
            pass

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(cert, key)
        server.socket = context.wrap_socket(server.socket, server_side=True)
        thread = Thread(target=server.serve_forever)
        thread.start()
        try:
            yield f"https://127.0.0.1:{server.server_port}/data", cert, records
        finally:
            server.shutdown()
            thread.join()


def observe(port, name, method, target, headers):
    connection = HTTPConnection("127.0.0.1", port, timeout=14)
    try:
        connection.request(method, target, headers={"Connection": "close", **headers})
        response = connection.getresponse()
        selected = {key.lower(): value for key, value in response.getheaders()
                    if key.lower() in SUPPORTED_HEADERS}
        return {"case": name, "method": method, "target": target, "request_headers": headers,
                "status": response.status, "headers": selected, "body": response.read().decode()}
    finally:
        connection.close()


def collect(source):
    with tempfile.TemporaryDirectory(prefix="v150-cweather-") as directory, provider(Path(directory)) as upstream:
        address, ca, records = upstream
        settings = {
            "BASE_URL": address,
            "API_KEY": UPSTREAM_TOKEN,
            "FRONTEND_URL": ORIGIN,
            "PYTHON_DOTENV_DISABLED": "1",
            "NO_PROXY": "127.0.0.1",
            "SSL_CERT_FILE": str(ca),
        }
        with patch.dict("os.environ", settings), cpython_server(source, "main:app") as port:
            cases = [observe(port, *case) for case in CASES]
        with patch.dict("os.environ", settings | {"API_KEY": ""}), cpython_server(source, "main:app") as port:
            cases.append(observe(port, "missing-settings", "GET", "/weather?city=Seoul", {}))
        with patch.dict("os.environ", settings | {"SSL_CERT_FILE": ""}), cpython_server(source, "main:app") as port:
            cases.append(observe(port, "untrusted-certificate", "GET", "/weather?city=Seoul", {}))

    assert [case["status"] for case in cases] == [200, 200, 400, 200, 429, 422, 500, 500], cases
    assert json.loads(cases[3]["body"]) == REFERENCE_JSON
    assert json.loads(cases[4]["body"]) == {"detail": {"error": "fixture rate limit"}}
    assert [case["headers"].get("access-control-allow-origin") for case in cases[1:4]] == [
        ORIGIN, None, ORIGIN,
    ]
    assert records == [{"method": "GET", "path": "/data",
                        "query": {"key": [UPSTREAM_TOKEN], "q": [city], "aqi": ["yes"]}}
                       for city in ("Seoul", "Quota")], records
    return {"cases": cases, "provider_requests": records,
            "source": {name: digest(source / name) for name in ("main.py", "requirements.txt")}}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, required=True)
    target = parser.add_mutually_exclusive_group(required=True)
    target.add_argument("--write", type=Path)
    target.add_argument("--expect", type=Path)
    args = parser.parse_args()
    result = collect(args.source.resolve())
    if args.write:
        args.write.write_text(json.dumps(result, indent=2, ensure_ascii=False, sort_keys=True) + "\n",
                              encoding="utf-8")
    else:
        expected = json.loads(args.expect.read_text(encoding="utf-8"))
        assert result["source"] == expected["source"], "Use the byte-preserving export of the pinned CWeather backend"
        assert result == expected, result
    print(f"CWeather CPython TCP {len(result['cases'])}/8, provider requests {len(result['provider_requests'])}/2")


if __name__ == "__main__":
    main()
