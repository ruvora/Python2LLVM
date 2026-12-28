import importlib.metadata
import json
from pathlib import Path
import socket
import subprocess
import sys
import time
import urllib.error
import urllib.request
from urllib.parse import unquote


async def asgi_response(app, method, target, body=b"", headers=()):
    path, _, query = target.partition("?")
    chunks = []
    head = None

    async def send(message):
        nonlocal head
        if message["type"] == "http.response.start":
            head = message["status"], tuple(message["headers"])
        elif message["type"] == "http.response.body":
            chunks.append(message["body"])

    async def receive():
        return {"type": "http.request", "body": body, "more_body": False}

    await app({
        "type": "http", "http_version": "1.1", "scheme": "http", "method": method,
        "path": unquote(path), "raw_path": path.encode("ascii"), "query_string": query.encode("ascii"),
        "headers": list(headers), "server": ("testserver", 80),
    }, receive, send)
    assert head is not None, (method, target)
    return (*head, b"".join(chunks))


def assert_wire_response(actual, response):
    observed = response.status, response.headers, response.body
    assert actual == observed, (actual, observed)


def check(directory, entry, factory, cases, ready_path):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    command = [
        sys.executable, "-B", "-m", "uvicorn", entry, "--port", str(port),
        "--log-level", "warning",
    ]
    if factory:
        command.append("--factory")
    origin = f"http://127.0.0.1:{port}"
    opener = urllib.request.build_opener(NoRedirect())
    with subprocess.Popen(command, cwd=directory) as server:
        try:
            for _ in range(100):
                if server.poll() is not None:
                    raise RuntimeError(f"{entry} exited during startup")
                try:
                    with opener.open(origin + ready_path, timeout=1):
                        break
                except urllib.error.URLError:
                    time.sleep(0.05)
            else:
                raise RuntimeError(f"{entry} did not start")
            for label, method, path, data, status, expected in cases:
                request = urllib.request.Request(
                    origin + path, data=data, method=method,
                    headers={"Content-Type": "application/json"} if data is not None else {},
                )
                try:
                    response = opener.open(request, timeout=3)
                except urllib.error.HTTPError as error:
                    response = error
                with response:
                    raw = response.read()
                    body = json.loads(raw) if raw else None
                    assert response.status == status, (label, response.status, body)
                    if callable(expected):
                        assert expected(body, response.headers), (label, body, dict(response.headers))
                    else:
                        assert body == expected, (label, body, expected)
                    headers = {
                        key: value for key in ("content-type", "allow", "location")
                        if (value := response.headers.get(key)) is not None
                    }
                    if "location" in headers:
                        headers["location"] = headers["location"].removeprefix(origin)
                    print(json.dumps({"case": label, "status": status, "headers": headers, "body": body},
                                     ensure_ascii=True), flush=True)
        finally:
            server.terminate()
            server.wait(timeout=10)


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def fields(*errors):
    return lambda value, _: [(entry["loc"], entry["type"]) for entry in value["detail"]] == list(errors)


def reference_cases():
    prefix = "/api/v1/cards"
    card = {"key": "blue", "label": "Blue", "count": 1}
    initial = b'{"details":{"label":"Blue","note":null},"tags":["ocean"]}'
    cards = [
        ("A8A-01", "GET", prefix + "/summary", None, 200, {"size": 0}),
        ("A8A-02", "POST", prefix + "/blue", initial, 201, card),
        ("A8A-03", "GET", prefix + "/blue", None, 200, card),
        ("A8A-04", "POST", prefix + "/blue", initial, 409, {"detail": "card exists"}),
        ("A8A-05", "POST", prefix + "/bad", b'{"details":{"label":"x"},"count":0}', 422,
         fields((["body", "details", "label"], "string_too_short"), (["body", "count"], "greater_than_equal"))),
        ("A8A-06", "POST", prefix + "/bad", b'{"details":{"label":"Blue"},"count":null}', 422,
         fields((["body", "count"], "int_type"))),
        ("A8A-07", "POST", prefix + "/bad", b'{"details":', 422, fields((["body", 11], "json_invalid"))),
        ("A8A-08", "PUT", prefix + "/%62lue", b'{"details":{"label":"New"},"count":2}', 200,
         {"key": "blue", "label": "New", "count": 2}),
        ("A8A-09", "GET", prefix + "/summary", None, 200, {"size": 1}),
        ("A8A-10", "PATCH", prefix + "/blue", None, 405,
         lambda value, headers: value == {"detail": "Method Not Allowed"} and headers["Allow"] == "POST"),
        ("A8A-11", "DELETE", prefix + "/blue", None, 204, None),
        ("A8A-12", "GET", prefix + "/blue", None, 404, {"detail": "card not found"}),
        ("A8A-13", "GET", prefix + "/summary", None, 200, {"size": 0}),
    ]
    product = {"id": 9, "name": "Notebook", "description": "Lined", "price": 3.25, "quantity": 12}
    products = [
        ("A8B-01", "GET", "/", None, 200, "Hello world"),
        ("A8B-02", "GET", "/products/", None, 200, lambda value, _: [row["id"] for row in value] == [1, 2, 3, 4]),
        ("A8B-03", "GET", "/products/9", None, 200, {"error": "Product not found"}),
        ("A8B-04", "POST", "/products/", json.dumps(product).encode(), 200,
         {"message": "Product created successfully", "product": product}),
        ("A8B-05", "GET", "/products/9", None, 200, product),
        ("A8B-06", "GET", "/products/no", None, 422, fields((["path", "product_id"], "int_parsing"))),
        ("A8B-07", "POST", "/products/", b'{"id":8,"name":"Bad","description":"Bad","price":"oops","quantity":null}',
         422, fields((["body", "price"], "float_parsing"), (["body", "quantity"], "int_type"))),
        ("A8B-08", "GET", "/products/", None, 200,
         lambda value, _: [row["id"] for row in value] == [1, 2, 3, 4, 9] and value[-1] == product),
        ("A8B-09", "GET", "/products", None, 307, lambda value, headers: headers["Location"].endswith("/products/")),
        ("A8B-10", "DELETE", "/products/9", None, 405,
         lambda value, headers: value == {"detail": "Method Not Allowed"} and headers["Allow"] == "GET"),
        ("A8B-11", "GET", "/no-such-route", None, 404, {"detail": "Not Found"}),
    ]
    return cards, products


def main():
    a8a, a8b = map(Path, sys.argv[1:])
    versions = {name: importlib.metadata.version(name)
                for name in ("fastapi", "pydantic", "pydantic-core", "starlette", "uvicorn")}
    print(json.dumps({"python": sys.version.split()[0], **versions}), flush=True)
    cards, products = reference_cases()
    check(a8a, "main:create_catalog", True, cards, "/api/v1/cards/summary")
    check(a8b, "main:app", False, products, "/")


if __name__ == "__main__":
    main()
