"""Record the unchanged independent FastAPI application's HTTP and SQL behavior."""

import argparse
import asyncio
from importlib.metadata import version
import json
from pathlib import Path
import sys

import asyncpg

from check_service_integration import cpython_server, raw_response


DSN = "postgresql://postgres@127.0.0.1/postgres"
CASES = [
    ("GET", "/users/", b""),
    ("GET", "/users/absent@example.org", b""),
    ("POST", "/users/", b'{"name":"Ada","email":"ada@example.org"}'),
    ("GET", "/users/ada@example.org", b""),
    ("POST", "/users/bulk", b'[{"name":"Eve","email":"eve@example.org"},{"name":"Lin","email":"lin@example.org"}]'),
    ("GET", "/users/eve@example.org", b""),
    ("GET", "/users/?limit=0", b""),
    ("GET", "/users/?limit=bad", b""),
    ("POST", "/users/", b'{"name":"invalid"}'),
]


async def database_receipt():
    connection = await asyncpg.connect(DSN)
    try:
        return {
            "postgresql": await connection.fetchval("SHOW server_version_num"),
            "users": [dict(row) for row in await connection.fetch("SELECT name, email FROM users ORDER BY email")],
            "migrations": [dict(row) for row in await connection.fetch(
                "SELECT version, name FROM schema_migrations ORDER BY version",
            )],
        }
    finally:
        await connection.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    arguments = parser.parse_args()
    assert sys.version_info[:3] == (3, 14, 8)
    with cpython_server(arguments.source.resolve(), "src.main:app") as port:
        responses = []
        for method, path, body in CASES:
            status, headers, wire = raw_response(port, method, path, body)
            responses.append({
                "method": method, "path": path, "request": body.decode(),
                "status": status, "headers": headers, "body": wire.decode(),
            })
    assert [item["status"] for item in responses] == [200] * 7 + [422, 422]
    print(json.dumps({
        "python": ".".join(str(item) for item in sys.version_info[:3]),
        "packages": {name: version(name) for name in ("fastapi", "pydantic", "uvicorn", "asyncpg")},
        "http": responses,
        "database": asyncio.run(database_receipt()),
    }, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
