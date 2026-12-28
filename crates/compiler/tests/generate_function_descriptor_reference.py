"""Developer-only CPython oracle; never used by generated native applications."""
import hashlib
import json
from pathlib import Path
import subprocess
import sys

assert sys.version_info[:3] == (3, 14, 8), sys.version
root = Path(__file__).resolve().parent
cases = []
for name in ("core", "errors"):
    directory = root / "fixtures" / "compat_function_descriptors" / name
    source = (directory / "main.py").read_text(encoding="utf-8").replace("\r\n", "\n")
    result = subprocess.run(
        [sys.executable, "-B", str(directory / "main.py")],
        capture_output=True,
        encoding="utf-8",
        env={**__import__("os").environ, "PYTHONIOENCODING": "utf-8"},
        check=True,
    )
    assert not result.stderr, result.stderr
    cases.append({
        "name": name,
        "sources_sha256": {"main.py": hashlib.sha256(source.encode()).hexdigest()},
        "stdout": result.stdout.replace("\r\n", "\n"),
    })
result = {
    "reference": sys.version,
    "runtime_python_dependency": False,
    "reference_sources": [
        "https://github.com/python/cpython/blob/v3.14.8/Objects/funcobject.c#L1197",
        "https://github.com/python/cpython/blob/v3.14.8/Objects/typeobject.c",
    ],
    "cases": cases,
}
(root / "fixtures" / "compat_function_descriptors-python314.json").write_text(
    json.dumps(result, ensure_ascii=False, indent=2) + "\n", encoding="utf-8", newline="\n"
)
