"""Run the generated ELF and instrumented support objects through TCP."""

import argparse
import json
import os
from pathlib import Path
import socket
import struct
import subprocess
import tempfile

from check_model_schema import INVENTORY
from check_route_graph import FIXTURES
from check_service_product import request, serve
from route_graph import service_analyzer
from service_ir import compiler_input


def build(compiler, host, source, module, entry, concurrency, output):
    analyzer, graph = service_analyzer(source, module, entry)
    plan = compiler_input(graph, analyzer, concurrency=concurrency)
    with tempfile.TemporaryDirectory() as place:
        stage = Path(place)
        subprocess.run([compiler, "emit-service", stage, "-O2", "--asan"],
                       input=json.dumps(plan).encode(), check=True)
        subprocess.run(["cc", "-no-pie", "-fsanitize=address,undefined", "-Wl,--gc-sections",
                        *sorted(stage.glob("*.o")), host, "-ldl", "-lpthread", "-lm", "-o", output],
                       check=True)
    symbols = subprocess.check_output(["nm", "-u", output], text=True)
    assert "__asan_report_" in symbols and "__ubsan_handle_" in symbols, symbols


def disconnect(port, request_bytes, *, wait_for_head=False):
    with socket.create_connection(("127.0.0.1", port), timeout=3) as peer:
        peer.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 1024)
        peer.sendall(request_bytes)
        if wait_for_head:
            head = b""
            while b"\r\n\r\n" not in head:
                data = peer.recv(256)
                assert data, head
                head += data
            assert head.startswith(b"HTTP/1.1 200 "), head
        peer.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--compiler", required=True, type=Path)
    parser.add_argument("--host", required=True, type=Path)
    parser.add_argument("--external", required=True, type=Path)
    args = parser.parse_args()
    os.environ["ASAN_OPTIONS"] = "detect_leaks=1:halt_on_error=1"
    os.environ["UBSAN_OPTIONS"] = "halt_on_error=1:print_stacktrace=1"
    with tempfile.TemporaryDirectory() as directory:
        target = Path(directory)
        build(args.compiler, args.host, INVENTORY, "app", "create_app", "preserve", target / "a7b")
        with serve(target / "a7b") as port:
            disconnect(port, b"POST /reservations HTTP/1.1\r\nHost: testserver\r\n"
                       b"Content-Type: application/json\r\nContent-Length: 4096\r\n\r\n{")
            assert request(port, "GET", "/stock/notebook", 200)["available"] == 5
            request(port, "POST", "/reservations", 422, b'{"sku":"notebook","units":0}')
            request(port, "POST", "/reservations", 201, b'{"sku":"notebook","units":5}')
            request(port, "POST", "/reservations", 409, b'{"sku":"notebook","units":1}')

        build(args.compiler, args.host, FIXTURES / "a8a", "main", "create_catalog", "sequential", target / "a8a")
        with serve(target / "a8a") as port:
            path = "/api/v1/cards/test"
            request(port, "POST", path, 201, b'{"details":{"label":"Fixture"},"tags":["1","2"]}')
            request(port, "GET", path, 200)
            request(port, "PUT", path, 200, b'{"details":{"label":"Changed"}}')
            request(port, "DELETE", path, 204)
            request(port, "GET", path, 404)

        build(args.compiler, args.host, args.external.resolve(), "main", "app", "sequential", target / "a8b")
        with serve(target / "a8b") as port:
            item = {"id": 91, "name": "Large", "description": "x" * (1 << 19), "price": 0.99, "quantity": 2}
            request(port, "POST", "/products/", 200, json.dumps(item).encode())
            disconnect(port, b"GET /products/ HTTP/1.1\r\nHost: testserver\r\nConnection: close\r\n\r\n",
                       wait_for_head=True)
            assert request(port, "GET", "/products/91", 200) == item
    print("ASan/UBSan/LeakSanitizer: 3 standalone services, request and response disconnects, and clean shutdown")


if __name__ == "__main__":
    main()
