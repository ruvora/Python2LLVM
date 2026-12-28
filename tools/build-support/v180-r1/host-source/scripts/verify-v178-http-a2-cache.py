"""Compare request-local dependency caching in CPython and the a2 Native ELF."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from importlib.metadata import version
import json
from pathlib import Path
import runpy
from threading import Barrier
import sys


ROOT = Path(__file__).resolve().parents[1]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("native", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--weight", type=int, default=10)
    args = parser.parse_args()
    assert sys.version_info[:3] == (3, 14, 8) and version("fastapi") == "0.167.0"
    shared_path = ROOT / "scripts/verify-v178-http-a1.py"
    shared = runpy.run_path(str(shared_path))
    server, request = shared["server"], shared["request"]
    args.out.mkdir(parents=True, exist_ok=False)
    urls = ["/cache", "/seed", "/cache", "/seed", "/cache", "/seed"]
    parallel_urls = ["/seed", "/cache"] * 8

    def execute(port):
        sequential = [request(port, "GET", path) for path in urls]
        start = Barrier(len(parallel_urls), timeout=5)

        def query(path):
            start.wait()
            return request(port, "GET", path)

        with ThreadPoolExecutor(max_workers=len(parallel_urls)) as pool:
            concurrent = list(pool.map(query, parallel_urls))
        return sequential + concurrent

    with server([sys.executable, str(shared_path), "--serve", str(args.source)], args.out / "cpython.log") as port:
        reference = execute(port)
    with server([str(args.native)], args.out / "native.log") as port:
        actual = execute(port)
    assert reference == actual, (reference, actual)
    for path, (status, headers, body) in zip(urls + parallel_urls, actual):
        assert status == 200 and headers["x-reference-framework"] == ["fastapi"]
        if path == "/cache":
            assert json.loads(body) == {"first": 1, "refresh": 2, "again": 1,
                                        "weight": 2 + args.weight, "weight_again": 2 + args.weight}
        else:
            assert json.loads(body) == {"seed": 1, "cached": 1, "refresh": 2, "cached_again": 1}
    assert (args.out / "native.log").read_text().count("after=1 restored=1") == len(actual)
    results = {"sequential": len(urls), "concurrent": len(parallel_urls), "stack_mib": 8,
               "tcp": [{"path": path, "status": result[0], "body": json.loads(result[2])}
                       for path, result in zip(urls + parallel_urls, actual)]}
    (args.out / "cache-tcp.json").write_text(json.dumps(results, indent=2) + "\n", encoding="utf-8")
    print(f"{len(actual)} dependency-cache TCP comparisons passed ({len(parallel_urls)} concurrent)")


if __name__ == "__main__":
    main()
