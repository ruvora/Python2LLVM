"""Exercise the installed Native HTTPX compatibility path over real TCP."""

import argparse
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import socket
import ssl
import struct
import subprocess
import tempfile
from threading import Event, Thread
from time import sleep
from urllib.parse import parse_qs, urlsplit
from unittest.mock import patch

from check_service_integration import cpython_server
from check_service_product import build, refused, serve, service_fixture
from check_service_safety import build as build_sanitized
from check_v150_middleware import wire
from check_service_ir import input_for, lower as lower_service


APP = """
import os
from fastapi import FastAPI, HTTPException
from fastapi.middleware.cors import CORSMiddleware
from fastapi.responses import PlainTextResponse
import httpx as upstream

BASE_URL: str = os.environ["A4_PROVIDER"]
TOKEN: str = os.environ["A4_TOKEN"]
app = FastAPI(openapi_url=None)
app.add_middleware(CORSMiddleware, allow_origins=["https://client.example"])

@app.exception_handler(418)
async def replace_error(request, exc):
    return PlainTextResponse("middleware handled upstream status", status_code=418)

@app.get("/health")
def health() -> int:
    return 42

@app.get("/weather")
async def weather(city: str, path: str):
    params = {"key": TOKEN, "q": city, "aqi": "yes"}
    async with upstream.AsyncClient(timeout=1) as client:
        response = await client.get(BASE_URL + path, params=params)
        if response.status_code != 200:
            raise HTTPException(status_code=response.status_code, detail=response.json())
        return response.json()

@app.get("/redirect")
async def redirect():
    async with upstream.AsyncClient(timeout=1, follow_redirects=True) as client:
        response = await client.get(BASE_URL + "/redirect")
        return response.json()

@app.get("/post")
async def send():
    async with upstream.AsyncClient(timeout=1) as client:
        response = await client.post(BASE_URL + "/submit", json={"input": [True, None]},
                                     headers={"X-Profile": "bounded"})
        empty = await client.post(BASE_URL + "/empty", json=None)
        return response.json()

@app.get("/reuse")
async def reuse():
    async with upstream.AsyncClient(timeout=1) as client:
        first = await client.get(BASE_URL + "/peer")
        second = await client.get(BASE_URL + "/peer")
        return second.json()
"""

JSON_INPUT = ('{"zero":-0,"negative_zero":-0.0,"small":1e-7,"large":1e16,'
              '"tie":965083720972892.25,"integer":1234567890123456789012345678901234567890,"text":"서울😀"}')
JSON_OUTPUT = ('{"zero":0,"negative_zero":-0.0,"small":1e-07,"large":1e+16,'
               '"tie":965083720972892.2,"integer":1234567890123456789012345678901234567890,"text":"서울😀"}').encode()
JSON_ENCODINGS = {
    "utf8": ("utf-8", b""),
    "utf8-bom": ("utf-8", b"\xef\xbb\xbf"),
    "utf16-le": ("utf-16-le", b""),
    "utf16-be": ("utf-16-be", b""),
    "utf16-le-bom": ("utf-16-le", b"\xff\xfe"),
    "utf16-be-bom": ("utf-16-be", b"\xfe\xff"),
    "utf32-le": ("utf-32-le", b""),
    "utf32-be": ("utf-32-be", b""),
    "utf32-le-bom": ("utf-32-le", b"\xff\xfe\x00\x00"),
    "utf32-be-bom": ("utf-32-be", b"\x00\x00\xfe\xff"),
}


@contextmanager
def provider(work, *, tls_enabled=True):
    cert, key = work / "provider.crt", work / "provider.key"
    ca = work / "provider-ca.crt"
    if tls_enabled:
        ca_key, csr, ext = work / "provider-ca.key", work / "provider.csr", work / "provider.ext"
        ext.write_text("basicConstraints=critical,CA:FALSE\n"
                       "keyUsage=critical,digitalSignature,keyEncipherment\n"
                       "extendedKeyUsage=serverAuth\nsubjectAltName=IP:127.0.0.1\n", encoding="ascii")
        for command in (
            ["req", "-x509", "-newkey", "rsa:2048", "-noenc", "-days", "1",
             "-subj", "/CN=Python2LLVM HTTP fixture CA",
             "-addext", "basicConstraints=critical,CA:TRUE",
             "-addext", "keyUsage=critical,keyCertSign,cRLSign", "-keyout", ca_key, "-out", ca],
            ["req", "-new", "-newkey", "rsa:2048", "-noenc", "-subj", "/CN=127.0.0.1",
             "-keyout", key, "-out", csr],
            ["x509", "-req", "-in", csr, "-CA", ca, "-CAkey", ca_key, "-set_serial", "1",
             "-days", "1", "-extfile", ext, "-out", cert],
            ["verify", "-purpose", "sslserver", "-verify_ip", "127.0.0.1", "-CAfile", ca, cert],
        ):
            subprocess.run(["openssl", *command], check=True, capture_output=True)
    records = []
    started, release = Event(), Event()

    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def do_GET(self):
            url = urlsplit(self.path)
            records.append((self.command, url.path, parse_qs(url.query), self.client_address[1]))
            if url.path == "/hold":
                started.set()
                release.wait(3)
            if url.path == "/slow":
                sleep(1.5)
            if url.path == "/truncate":
                self.send_response(200)
                self.send_header("Content-Length", "400")
                self.end_headers()
                self.wfile.write(b'{')
                self.close_connection = True
                return
            if url.path == "/bad-json":
                return self.send(200, b'{invalid')
            if url.path == "/redirect":
                return self.send(302, b'{"next":true}', location="/data")
            if url.path == "/limited":
                return self.send(429, b'{"error":{"quota":[1,null,false]}}')
            if url.path == "/override":
                return self.send(418, b'{"upstream":"ignored by the registered status handler"}')
            if url.path.startswith("/json/"):
                _, _, encoding, status = url.path.split("/")
                if encoding == "truncated":
                    return self.send(int(status), b"\xff\xfe{\x00}")
                codec, bom = JSON_ENCODINGS[encoding]
                return self.send(int(status), bom + JSON_INPUT.encode(codec))
            self.send(200, b' { "weather": [null,true,{"city":"Seoul"}], "value": 3.0, "value": 4.0 } ')

        def do_POST(self):
            body = self.rfile.read(int(self.headers["Content-Length"]))
            if self.path == "/empty":
                assert not body and "Content-Type" not in self.headers
                records.append((self.command, self.path, None, self.client_address[1]))
                return self.send(200, b'null')
            records.append((self.command, self.path, json.loads(body), self.client_address[1]))
            assert self.headers["Content-Type"] == "application/json"
            assert self.headers["X-Profile"] == "bounded"
            self.send(200, b'{"saved":true}')

        def send(self, status, body, *, location=None):
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            if location is not None:
                self.send_header("Location", location)
            self.end_headers()
            try:
                self.wfile.write(body)
            except OSError:
                pass

        def log_message(self, *args):
            pass

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        if tls_enabled:
            tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            tls.load_cert_chain(cert, key)
            server.socket = tls.wrap_socket(server.socket, server_side=True)
        thread = Thread(target=server.serve_forever)
        thread.start()
        try:
            scheme = "https" if tls_enabled else "http"
            yield f"{scheme}://127.0.0.1:{server.server_port}", ca, records, started, release
        finally:
            release.set()
            server.shutdown()
            thread.join()


CASES = [
    ("/weather?city=S%C3%A3o+Paulo~%2A&path=/data", 200),
    ("/weather?city=Quota&path=/limited", 429),
    ("/weather?city=Seoul&path=/override", 418),
    ("/weather?city=Seoul&path=/bad-json", 500),
    ("/weather?city=Seoul&path=/truncate", 500),
    ("/weather?city=Seoul&path=/redirect", 302),
    ("/redirect", 200),
    ("/post", 200),
    ("/reuse", 200),
]


def verify_json(port):
    results = []
    for encoding in JSON_ENCODINGS:
        for status in (200, 429):
            reply = wire(port, f"/weather?city=Seoul&path=/json/{encoding}/{status}")
            body = JSON_OUTPUT if status == 200 else b'{"detail":' + JSON_OUTPUT + b'}'
            assert (reply[0], reply[2]) == (status, body), (encoding, reply)
            results.append(reply)
    truncated = wire(port, "/weather?city=Seoul&path=/json/truncated/200")
    assert truncated[0] == 500, truncated
    return [*results, truncated]


def verify_proxy(work, source, binary):
    cases = (
        ("proxy-profile.test", ".proxy-profile.test", False),
        ("sub.proxy-profile.test", ".proxy-profile.test", True),
        ("notproxy-profile.test", ".proxy-profile.test", False),
        ("proxy-profile.test", "proxy-profile.test", True),
        ("sub.proxy-profile.test", "proxy-profile.test", True),
        ("proxy-profile.test", "other.test, *", True),
        ("127.0.0.1", "127.0.0.1", True),
        ("localhost", "localhost", True),
        ("sub.localhost", "localhost", False),
    )
    with provider(work, tls_enabled=False) as (direct, _, direct_records, _, _), \
            provider(work, tls_enabled=False) as (proxy, _, proxy_records, _, _):
        base = {"A4_TOKEN": "synthetic-a4-token", "HTTP_PROXY": proxy, "http_proxy": proxy,
                "ALL_PROXY": "", "all_proxy": "", "NO_PROXY": ""}
        scenarios = [(host, {"no_proxy": bypass}, uses_direct) for host, bypass, uses_direct in cases]
        scenarios.extend((
            ("proxy-profile.test", {"NO_PROXY": "*", "no_proxy": ""}, False),
            ("proxy-profile.test", {"no_proxy": "", "http_proxy": ""}, True),
            ("proxy-profile.test", {"no_proxy": "", "http_proxy": "", "all_proxy": proxy}, False),
        ))
        path = "/weather?city=Seoul&path=/data"
        for host, settings, uses_direct in scenarios:
            address = direct.replace("127.0.0.1", host)
            with patch.dict(os.environ, base | {"A4_PROVIDER": address} | settings):
                start = len(direct_records), len(proxy_records)
                with cpython_server(source.parent, "main:app") as port:
                    reference = wire(port, path)
                first = len(direct_records) - start[0], len(proxy_records) - start[1]
                with serve(binary) as port:
                    actual = wire(port, path)
                totals = len(direct_records) - start[0], len(proxy_records) - start[1]
                expected = (1, 0) if uses_direct else (0, 1)
                assert reference[0] == 200 and actual == reference and first == expected, (
                    host, settings.get("no_proxy"), reference, actual, first, totals,
                )
                assert totals == tuple(count * 2 for count in expected), (host, settings.get("no_proxy"), totals)
        start = len(direct_records), len(proxy_records)
        for invalid in ("127.0.0.1/8", "https://proxy-profile.test", "::1", "0x7f000001"):
            settings = base | {"A4_PROVIDER": direct, "NO_PROXY": invalid, "no_proxy": invalid}
            with patch.dict(os.environ, settings):
                with serve(binary, shutdown_error="unsupported NO_PROXY entry") as port:
                    assert wire(port, path)[0] == 500
        assert (len(direct_records), len(proxy_records)) == start
    return len(scenarios)


def verify(port, records):
    start = len(records)
    results = [wire(port, path, headers={"Origin": "https://client.example"}) for path, _ in CASES]
    assert [reply[0] for reply in results] == [status for _, status in CASES], {
        "responses": results, "provider_requests": len(records) - start,
    }
    assert results[0][2] == b'{"weather":[null,true,{"city":"Seoul"}],"value":4.0}', results[0]
    assert json.loads(results[1][2]) == {"detail": {"error": {"quota": [1, None, False]}}}
    assert results[1][1]["access-control-allow-origin"] == ["https://client.example"]
    assert results[2][2] == b"middleware handled upstream status"
    observed = records[start:]
    assert observed[0][2] == {"key": ["synthetic-a4-token"], "q": ["São Paulo~*"], "aqi": ["yes"]}
    assert ("POST", "/empty", None) in [item[:3] for item in observed]
    assert observed[-1][1] == observed[-2][1] == "/peer" and observed[-1][3] == observed[-2][3]
    return results, [item[:3] for item in observed]


def verify_disconnect(port, started, release):
    with socket.create_connection(("127.0.0.1", port), timeout=2) as request:
        request.sendall(b"GET /weather?city=Seoul&path=/hold HTTP/1.1\r\nHost: localhost\r\n\r\n")
        assert started.wait(2)
        assert wire(port, "/health")[2] == b"42"
        request.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
    release.set()
    assert wire(port, "/weather?city=Seoul&path=/data")[0] == 200


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--cli", type=Path)
    mode.add_argument("--inspect", type=Path)
    parser.add_argument("--compiler", type=Path)
    parser.add_argument("--host", type=Path)
    parser.add_argument("--receipt", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="native-httpx-") as temp:
        work = Path(temp)
        source, project = service_fixture(work / "app", APP)
        if args.inspect:
            plan = input_for(source.parent, "main", "app")
            lowered = lower_service(args.inspect, plan)
            assert len(lowered["hir"]["routes"]) == 5
            assert all(not item["reads"] for item in plan["functions"])
            assert [item["name"] for item in plan["state"]["calls"]].count("pyrustc_http.environment") == 5
            return
        binary = work / "httpx.elf"
        build(args.cli, project, binary, host="generalized-http-client.a")
        archives = args.cli.resolve().parent / "service"
        for name in ("generalized-http.a", "generalized-io.a", "generalized.a", "generalized-postgresql-tls.a"):
            symbols = subprocess.check_output(["nm", "-C", archives / name], stderr=subprocess.DEVNULL)
            assert b"reqwest::" not in symbols, name
        assert b"synthetic-a4-token" not in binary.read_bytes()
        missing = dict(os.environ)
        missing.pop("A4_PROVIDER", None)
        process = subprocess.run([binary], env=missing, capture_output=True, timeout=5, check=False)
        assert process.returncode and b"listening" not in process.stdout
        proxy_cases = verify_proxy(work, source, binary)
        with provider(work) as (address, ca, records, started, release):
            settings = {"A4_PROVIDER": address, "A4_TOKEN": "synthetic-a4-token",
                        "SSL_CERT_FILE": str(ca), "NO_PROXY": "127.0.0.1,localhost", "no_proxy": "127.0.0.1,localhost"}
            with patch.dict(os.environ, settings):
                with cpython_server(source.parent, "main:app") as port:
                    expected = verify(port, records)
                    expected_json = verify_json(port)
                with serve(binary) as port:
                    actual = verify(port, records)
                    assert actual == expected, (actual, expected)
                    assert verify_json(port) == expected_json
                    verify_disconnect(port, started, release)
                slow_path = "/weather?city=Seoul&path=/slow"
                with cpython_server(source.parent, "main:app") as port:
                    timeout = wire(port, slow_path)
                with serve(binary) as port:
                    assert timeout[0] == 500 and wire(port, slow_path) == timeout
                if args.compiler:
                    sanitized = work / "httpx-sanitized.elf"
                    build_sanitized(args.compiler, args.host, source.parent, "main", "app", "preserve", sanitized)
                    with serve(sanitized, forbidden_diagnostic="Sanitizer") as port:
                        assert verify(port, records) == expected
                        assert verify_json(port) == expected_json
            for overrides in ({"SSL_CERT_FILE": ""}, {"A4_PROVIDER": address.replace("127.0.0.1", "localhost")}):
                with patch.dict(os.environ, settings | overrides):
                    with cpython_server(source.parent, "main:app") as port:
                        reference = wire(port, "/weather?city=Seoul&path=/data")
                    with serve(binary) as port:
                        assert reference[0] == 500 and wire(port, "/weather?city=Seoul&path=/data") == reference
        for old, new, diagnostic in (
            ("timeout=1)", "timeout=1, verify=False)", "verified TLS"),
            ("client.get(BASE_URL + path, params=params)", "client.stream(BASE_URL + path, params=params)", "GET or POST"),
            ("return response.json()", "return response", "escapes its supported operation"),
        ):
            source.write_text(APP.replace(old, new, 1), encoding="utf-8")
            refused(args.cli, project, binary, diagnostic)
    result = {"tcp_differential": len(CASES), "certificate_rejections": 2,
              "proxy_tcp": True, "timed_out_tcp": True,
              "json_wire_cases": len(expected_json), "proxy_routing_cases": proxy_cases,
              "unsupported_proxy_rejections": 4,
              "host_link_boundaries": True, "dynamic_error_middleware": True,
              "existing_elf_preservation": 3, "disconnect_and_concurrency": True,
              "sanitizer": bool(args.compiler)}
    if args.receipt:
        args.receipt.write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(result)


if __name__ == "__main__":
    main()
