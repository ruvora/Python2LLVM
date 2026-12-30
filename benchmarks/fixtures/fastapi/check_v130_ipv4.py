"""Verify the public service launchers across an unpublished Docker bridge."""
import argparse
from contextlib import contextmanager
from http.client import HTTPConnection, HTTPResponse
import json
from pathlib import Path
import re
import socket
import struct
import subprocess
import sys
from queue import Empty, Queue
from threading import Thread
import time
import uuid


BASE = "debian@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e"
SCRIPT = "/source/benchmarks/fixtures/fastapi/check_v130_ipv4.py"
NATIVE_READY = rb"(?:Python2LLVM service listening [0-9.]+:|pyr_http_a1 listening )(\d+)"
REFERENCE_READY = rb"Uvicorn running on http://[0-9.]+:(\d+)"
ORDER_CASES = [
    ("GET", "/health", "", 200),
    ("POST", "/v1/items/42", '{"title":"Ada","price":"3.20","details":{"labels":["new"]}}', 200),
    ("POST", "/v1/items/42", '{"title":"Ada","price":"3.20","quantity":0}', 422),
    ("GET", "/context", "", 200),
    ("GET", "/headers", "", 200),
    ("GET", "/stream", "", 200),
]
STOCK_CASES = [
    ("GET", "/stock/notebook", "", 200),
    ("POST", "/reservations", '{"sku":"notebook","units":2}', 201),
    ("POST", "/reservations", '{"sku":"notebook","units":4}', 409),
    ("POST", "/reservations", '{"sku":"notebook","units":0}', 422),
    ("GET", "/stock/notebook", "", 200),
]
INVALID = [
    ("--listen", "localhost:8000"),
    ("--listen", "[::1]:8000"),
    ("--listen", "256.0.0.1:8000"),
    ("--listen", "127.0.0.1:65536"),
    ("--listen", "127.0.0.1:"),
    ("--listen", "127.0.0.1:8000:1"),
    ("--listen",),
    ("+80",),
    ("8000", "extra"),
]


def docker(*args, check=True, timeout=40):
    return subprocess.run(["docker", *map(str, args)], check=check, timeout=timeout,
                          capture_output=True, text=True, encoding="utf-8")


@contextmanager
def sandbox(image, mount):
    group = f"pyr-ipv4-{uuid.uuid4().hex[:12]}"
    native, reference, peer = (f"{group}-{role}" for role in ("native", "reference", "peer"))
    source = f"type=bind,source={Path(__file__).resolve().parents[3]},target=/source,readonly"
    docker("network", "create", "--internal", group)
    started = []
    try:
        for name, base, mounts in (
            (native, BASE, (mount,)),
            (reference, image, (mount, source)),
            (peer, image, (source,)),
        ):
            volumes = [argument for m in mounts for argument in ("--mount", m)]
            docker("run", "--detach", "--rm", "--name", name, "--network", group,
                   *volumes, base, "sleep", "infinity")
            started.append(name)
        addresses = [
            docker("inspect", "--format", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", name)
            .stdout.strip() for name in (native, reference, peer)
        ]
        assert len(set(addresses)) == 3 and all(addresses), addresses
        yield native, reference, peer, *addresses[:2]
    finally:
        for name in reversed(started):
            docker("rm", "-f", name, check=False)
        docker("network", "rm", group, check=False)


@contextmanager
def launch(container, command, pattern, *, exec_options=(), expected_trace=None):
    argv = ["docker", "exec", *exec_options, container, "sh", "-ec",
            'printf "process %s\\n" "$$"; exec "$@"', "service", *command]
    process = subprocess.Popen(argv, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    output, lines = [], Queue()

    def read_log():
        for line in process.stdout:
            output.append(line)
            lines.put(line)
        lines.put(None)

    reader = Thread(target=read_log, daemon=True)
    reader.start()
    pid = None
    port = None
    try:
        deadline = time.monotonic() + 12
        while time.monotonic() < deadline:
            try:
                line = lines.get(timeout=max(0, deadline - time.monotonic()))
            except Empty:
                break
            if line is None:
                break
            match = re.fullmatch(rb"process (\d+)\r?\n", line)
            if match:
                pid = match[1].decode()
            # Docker multiplexes stdout and stderr, so either notice can arrive first.
            ready = re.search(pattern, line)
            if ready:
                port = int(ready[1])
            if port is not None and pid is not None:
                yield port
                return
        raise AssertionError(b"".join(output).decode(errors="replace"))
    finally:
        if process.poll() is None and pid:
            docker("exec", container, "sh", "-ec", 'kill -TERM "$1"', "shutdown", pid)
        try:
            status = process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait(timeout=5)
            raise
        finally:
            reader.join(timeout=3)
            process.stdout.close()
        assert status == 0 or (pattern == REFERENCE_READY and status in (143, -15)), (
            status, b"".join(output).decode(errors="replace"),
        )
        if expected_trace is not None:
            assert b"".join(output).splitlines().count(expected_trace) == 1, output


def tcp(host, port, method, path, body):
    server = HTTPConnection(host, port, timeout=5)
    try:
        server.request(method, path, body=body.encode(), headers={
            "host": "ipv4.test", "content-type": "application/json",
            "connection": "close", "x-request-id": "ipv4-context",
        })
        response = server.getresponse()
        return response.status, response.headers.get("content-type"), response.headers.get_all("set-cookie"), response.read()
    finally:
        server.close()


def refuse_connection(host, port):
    try:
        with socket.create_connection((host, port), timeout=4):
            raise AssertionError(f"unexpected connection to {host}:{port}")
    except ConnectionRefusedError:
        pass


def differential(host, port, reference, reference_port, order):
    cases = ORDER_CASES if order else STOCK_CASES
    for method, path, body, status in cases:
        expected = tcp(reference, reference_port, method, path, body)
        actual = tcp(host, port, method, path, body)
        assert actual == expected and actual[0] == status, (method, path, expected, actual)

    with socket.create_connection((host, port), timeout=5) as peer:
        peer.settimeout(5)
        if order:
            peer.sendall(b"GET /stream HTTP/1.1\r\nHost: ipv4.test\r\nConnection: close\r\n\r\n")
            with HTTPResponse(peer) as response:
                response.begin()
                assert response.status == 200 and response.read(6) == b"first\n"
                peer.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
        else:
            peer.sendall(b"POST /reservations HTTP/1.1\r\nHost: ipv4.test\r\n"
                         b"Content-Type: application/json\r\nContent-Length: 1024\r\n\r\n{")
            peer.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
    path = cases[0][1]
    assert tcp(host, port, "GET", path, "") == tcp(reference, reference_port, "GET", path, "")


def local_probe(container, port, path, *, accepts):
    result = docker("exec", container, "bash", "-ec", r"""
        exec 3<>"/dev/tcp/127.0.0.1/$1"
        printf 'GET %s HTTP/1.1\r\nHost: ipv4.test\r\nConnection: close\r\n\r\n' "$2" >&3
        timeout 5 cat <&3
    """, "probe", port, path, check=False)
    if accepts:
        assert result.returncode == 0 and "HTTP/1.1 200 OK" in result.stdout, result
    else:
        assert result.returncode != 0 and "Connection refused" in result.stderr, result


def listener_failure(container, executable, args, code, detail=None):
    result = docker("exec", container, executable, *args, check=False, timeout=8)
    assert result.returncode == code, (args, result)
    assert not re.search(NATIVE_READY, result.stderr.encode()), result
    assert detail is None or detail in result.stderr, result


def verify(binary_root, container, reference, peer, host, oracle, *, packaged=False):
    python = "/tmp/ipv4-reference/bin/python"
    services = ("legacy-order", "a7b") if packaged else ("legacy-order", "legacy-inventory", "a7b")
    for name in services:
        executable = f"{binary_root}/{name}.elf"
        order = name == "legacy-order"
        entry = "order-service.app:create_app" if order else "inventory-service.app:create_app"
        path = "/health" if order else "/stock/notebook"
        for args in INVALID:
            listener_failure(container, executable, args, 2, "usage: service")
        invalid_ip = "192.0.2.1:0"
        listener_failure(container, executable, ("--listen", invalid_ip), 1,
                         f"cannot bind IPv4 {invalid_ip}: Cannot assign requested address")

        for args in ([], ["0"], ["--listen", "127.0.0.1:0"]):
            with launch(container, [executable, *args], NATIVE_READY) as port:
                if not args:
                    assert port == 8000
                local_probe(container, port, path, accepts=True)
                docker("exec", peer, "python", "-B", SCRIPT, "--refused", host, port)

        options = ("--env", "PYR_HTTP_A4_HOLD_MS=100", "--env", "PYR_HTTP_A4_TRACE=1") if order else ()
        expected_trace = b"app:cancel:stream" if order else None
        for address in ("0.0.0.0", host):
            command = [python, "-B", "-m", "uvicorn", entry, "--factory", "--host",
                       "0.0.0.0", "--port", "0", "--http", "h11", "--no-access-log"]
            with (launch(reference, command, REFERENCE_READY,
                         exec_options=("--workdir", "/source/examples")) as reference_port,
                  launch(container, [executable, "--listen", f"{address}:0"], NATIVE_READY,
                         exec_options=options, expected_trace=expected_trace) as port):
                local_probe(container, port, path, accepts=address == "0.0.0.0")
                docker("exec", peer, "python", "-B", SCRIPT, "--peer", host, port,
                       oracle, reference_port, "order" if order else "stock")
                listener_failure(container, executable, ("--listen", f"{host}:{port}"), 1,
                                 f"cannot bind IPv4 {host}:{port}: Address already in use")
            with launch(container, [executable, "--listen", f"{address}:{port}"], NATIVE_READY) as restarted:
                assert restarted == port
                docker("exec", peer, "python", "-B", SCRIPT, "--alive", host, port, path)
        print(f"{name}: {2 * len(ORDER_CASES if order else STOCK_CASES)} TCP comparisons, "
              "loopback isolation, invalid addresses, collision, reset, shutdown and rebind", flush=True)


def main():
    if len(sys.argv) > 1:
        if sys.argv[1] == "--peer":
            host, port, reference, reference_port, kind = sys.argv[2:]
            return differential(host, int(port), reference, int(reference_port), kind == "order")
        if sys.argv[1] == "--refused":
            host, port = sys.argv[2:]
            return refuse_connection(host, int(port))
        if sys.argv[1] == "--alive":
            host, port, path, *body = sys.argv[2:]
            result = tcp(host, int(port), "GET", path, "")
            assert result[0] == 200 and (not body or result[3] == body[0].encode()), result
            return

    parser = argparse.ArgumentParser()
    parser.add_argument("--image", required=True)
    parser.add_argument("--artifact-mount", required=True)
    parser.add_argument("--artifact-dir", default="/qualification")
    parser.add_argument("--wheels-dir")
    parser.add_argument("--packaged", action="store_true")
    args = parser.parse_args()
    with sandbox(args.image, args.artifact_mount) as (native, reference, peer, host, oracle):
        docker("exec", native, "sh", "-ec", "! command -v python3 && ! command -v cc")
        docker("exec", reference, "python", "-m", "venv", "/tmp/ipv4-reference")
        docker("exec", reference, "/tmp/ipv4-reference/bin/pip", "install",
               "--disable-pip-version-check", "--no-index", "--require-hashes", "-q",
               "--find-links", args.wheels_dir or f"{args.artifact_dir}/wheels",
               "-r", "/source/benchmarks/fixtures/fastapi/requirements-linux-amd64.txt",
               "-r", "/source/benchmarks/fixtures/fastapi/requirements-ipv4-reference.txt")
        verify(args.artifact_dir, native, reference, peer, host, oracle, packaged=args.packaged)
        if args.packaged:
            paths = (("calculator", "/", '{"message":"Welcome to FastAPI Calculator!"}'),
                     ("hello-v13", "/", '{"Hello":"World"}'),
                     ("combined", "/combined?value=2", "19"))
            for name, path, body in paths:
                with launch(native, [f"{args.artifact_dir}/{name}.elf", "--listen", f"{host}:0"],
                            NATIVE_READY) as port:
                    docker("exec", peer, "python", "-B", SCRIPT, "--alive", host, port, path, body)
            print("Calculator, hello-fastapi and combined app: packaged ELF reachable over external IPv4")


if __name__ == "__main__":
    main()
