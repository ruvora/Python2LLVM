"""Compare the original a1 FastAPI source and its direct-LLVM ELF over TCP."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager, closing
from http.client import HTTPConnection
from importlib.metadata import version
from importlib.util import module_from_spec, spec_from_file_location
import json
import os
from pathlib import Path
import platform
import resource
import socket
import subprocess
import sys
import time


def serve(source, port):
    import uvicorn

    spec = spec_from_file_location("v178_a1_cp_reference", source)
    module = module_from_spec(spec)
    spec.loader.exec_module(module)
    uvicorn.run(module.create_app(), host="127.0.0.1", port=port, http="h11", ws="none",
                loop="asyncio", access_log=False, log_level="error")


def set_stack():
    size = 8 * 1024 * 1024
    resource.setrlimit(resource.RLIMIT_STACK, (size, size))


@contextmanager
def server(command, log, fault=None):
    with socket.socket() as reserve:
        reserve.bind(("127.0.0.1", 0))
        port = reserve.getsockname()[1]
    env = dict(os.environ, PYR_HTTP_A1_TRACE="1")
    if fault is not None:
        env["PYR_HTTP_A1_FAULT"] = fault
    with log.open("wb") as sink:
        with subprocess.Popen([*command, str(port)], stdout=sink, stderr=sink,
                              env=env, preexec_fn=set_stack) as process:
            try:
                deadline = time.monotonic() + 10
                while True:
                    try:
                        with socket.create_connection(("127.0.0.1", port), timeout=1):
                            break
                    except ConnectionRefusedError as error:
                        if process.poll() is not None or time.monotonic() >= deadline:
                            raise RuntimeError(f"server did not start, see {log}") from error
                        time.sleep(0.02)
                yield port
            finally:
                process.terminate()
                try:
                    process.wait(timeout=8)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
                    raise
    assert process.returncode in (0, -15), log


def request(port, method, target, request_id=None):
    with closing(HTTPConnection("127.0.0.1", port, timeout=3)) as handle:
        headers = {"Connection": "close"}
        if request_id is not None:
            headers["x-request-id"] = request_id
        handle.request(method, target, headers=headers)
        response = handle.getresponse()
        observed = [response.status, {key: response.headers.get_all(key) for key in
                    ("content-type", "allow", "x-reference-framework")}, response.read().decode("utf-8")]
        return observed


def compare(source, native, out, target, blocked, service):
    cases = [("GET", target, None), ("GET", target, "normal"), ("GET", target, blocked),
             ("GET", target + "?one=1", None), ("GET", "/state", None),
             ("GET", "/missing", blocked), ("POST", target, blocked), ("GET", target, None)]
    parallel = [("GET", target, blocked if index % 2 else None) for index in range(12)]
    results = []
    native_log = out / "native.log"
    for command, log in [([sys.executable, __file__, "--serve", str(source)], out / "cpython.log"),
                         ([str(native)], native_log)]:
        with server(command, log) as port:
            sequential = [request(port, *case) for case in cases]
            with ThreadPoolExecutor(max_workers=6) as pool:
                jobs = [pool.submit(request, port, *case) for case in parallel]
                concurrent = [job.result() for job in jobs]
            results.append((sequential, concurrent))
    assert results[0] == results[1], results
    sequential, concurrent = results[1]
    assert [case[0] for case in sequential] == [200, 200, 409, 200, 200, 404, 405, 200]
    assert [case[0] for case in concurrent] == [200, 409] * 6
    assert json.loads(sequential[0][2])["service"] == service
    trace = native_log.read_text()
    request_count = len(cases) + len(parallel)
    assert trace.count("after=1 restored=1") == request_count and "restored=0" not in trace
    assert trace.count("predicate=1 status=409") == 7
    assert trace.count("cleanup phase=7 pending=0") == request_count
    return {"sequential": [dict(method=method, target=target, request_id=value, reply=reply)
                           for (method, target, value), reply in zip(cases, sequential)],
            "concurrent_status": [case[0] for case in concurrent], "middleware_restorations": request_count}


def verify_failures(native, out):
    checks = []
    for fault, expected in [("before-head", "phase=3 pending=1"),
                            ("before-transfer", "phase=5 pending=1"),
                            ("after-transfer", "phase=5 pending=0")]:
        log = out / f"{fault}.log"
        wire = bytearray()
        with server([str(native)], log, fault) as port:
            with socket.create_connection(("127.0.0.1", port), timeout=3) as handle:
                handle.sendall(b"GET /ready HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
                try:
                    while data := handle.recv(4096):
                        wire.extend(data)
                except ConnectionResetError:
                    pass
        line = bytes(wire).split(b"\r\n", 1)[0]
        if fault == "before-head":
            assert line.startswith(b"HTTP/1.1 500"), wire
        else:
            assert not wire or line.startswith(b"HTTP/1.1 200"), wire
            assert b"500 Internal Server Error" not in wire
        events = log.read_text()
        assert events.count(f"cleanup {expected}") == 1 and events.count("restored=1") == 1, events
        checks.append({"fault": fault, "status_line": line.decode(), "cleanup": expected})
    return checks


def main():
    if len(sys.argv) > 1 and sys.argv[1] == "--serve":
        serve(Path(sys.argv[2]), int(sys.argv[3]))
        return
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("native", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--route", default="/ready")
    parser.add_argument("--blocked", default="blocked")
    parser.add_argument("--service", default="a1")
    parser.add_argument("--faults", action="store_true")
    args = parser.parse_args()
    assert platform.python_version() == "3.14.8" and version("fastapi") == "0.167.0"
    args.out.mkdir(parents=True, exist_ok=False)
    result = compare(args.source, args.native, args.out, args.route, args.blocked, args.service)
    if args.faults:
        result["publication_failures"] = verify_failures(args.native, args.out)
    (args.out / "tcp.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(f"{len(result['sequential']) + len(result['concurrent_status'])} TCP comparisons passed")
    if args.faults:
        print(f"{len(result['publication_failures'])} publication and transfer failures verified")


if __name__ == "__main__":
    main()
