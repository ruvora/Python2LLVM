"""Record the A7-B CPython contract over a real loopback TCP listener."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from hashlib import file_digest
from http.client import HTTPConnection
from importlib.metadata import version
import json
from pathlib import Path
import platform
import socket
import subprocess
import sys
from threading import Barrier
import time


ROOT = Path(__file__).resolve().parents[1]
PACKAGES = {"fastapi": "0.167.0", "pydantic": "2.14.4", "starlette": "1.10.0",
            "anyio": "4.16.0", "uvicorn": "0.56.0"}


def serve():
    import uvicorn

    sys.path.insert(0, str(ROOT))
    from compat.web.apps.stock_reservation.app import create_app

    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        listener.listen()
        print(listener.getsockname()[1], flush=True)
        uvicorn.Server(uvicorn.Config(create_app(), http="h11", ws="none", loop="asyncio",
                                     access_log=False, log_level="error")).run(sockets=[listener])


def request(port, path, payload=None):
    with closing(HTTPConnection("127.0.0.1", port, timeout=3)) as client:
        if payload is None:
            client.request("GET", path)
        else:
            client.request("POST", path, json.dumps(payload), {"Content-Type": "application/json"})
        response = client.getresponse()
        assert response.getheader("content-type") == "application/json"
        return response.status, json.loads(response.read())


def validate(port):
    stock = "/stock/notebook"
    first = request(port, stock)
    assert first == (200, {"sku": "notebook", "available": 5})
    missing = request(port, "/stock/missing")
    assert missing == (404, {"detail": "unknown item"})
    rejected = request(port, "/reservations", {"sku": "", "units": 0, "extra": 1})
    assert rejected[0] == 422
    assert [error["loc"] for error in rejected[1]["detail"]] == [
        ["body", "sku"], ["body", "units"], ["body", "extra"],
    ]
    assert request(port, stock) == first
    start = Barrier(3, timeout=3)

    def reserve():
        start.wait()
        return request(port, "/reservations", {"sku": "notebook", "units": 2})

    with ThreadPoolExecutor(max_workers=3) as pool:
        calls = [pool.submit(reserve) for _ in range(3)]
        outcomes = [call.result() for call in calls]
    success = sorted((body for status, body in outcomes if status == 201), key=lambda body: body["remaining"])
    assert success == [
        {"sku": "notebook", "reserved": 2, "remaining": 1, "visits": [1, 1, 2]},
        {"sku": "notebook", "reserved": 2, "remaining": 3, "visits": [1, 1, 2]},
    ]
    conflict = [body for status, body in outcomes if status == 409]
    assert conflict == [{"detail": "insufficient stock"}]
    final_stock = request(port, stock)
    assert final_stock == (200, {"sku": "notebook", "available": 1})
    return {"initial": first, "missing": missing, "invalid": rejected,
            "concurrent": {"201": success, "409": conflict}, "final": final_stock}


def main():
    assert platform.python_version() == "3.14.8"
    assert all(version(package) == expected for package, expected in PACKAGES.items())
    with subprocess.Popen([sys.executable, __file__, "--serve"], stdout=subprocess.PIPE, text=True) as server:
        try:
            port = int(server.stdout.readline())
            deadline = time.monotonic() + 10
            while True:
                try:
                    request(port, "/stock/notebook")
                    break
                except ConnectionRefusedError:
                    if server.poll() is not None or time.monotonic() >= deadline:
                        raise
                    time.sleep(0.02)
            cases = validate(port)
        finally:
            server.terminate()
            try:
                server.wait(timeout=8)
            except subprocess.TimeoutExpired:
                server.kill()
                server.wait()
                raise
    app = ROOT / "compat/web/apps/stock_reservation"
    sources = {}
    for path in sorted(app.glob("*.py")):
        with path.open("rb") as stream:
            sources[path.name] = file_digest(stream, "sha256").hexdigest()
    print(json.dumps({"python": platform.python_version(), "packages": PACKAGES,
                      "transport": "TCP loopback", "sources": sources, "cases": cases}, indent=2))


if __name__ == "__main__":
    if sys.argv[1:] == ["--serve"]:
        serve()
    else:
        main()
