"""Regenerate native language source goldens with build-time CPython 3.14.

The generated executables are tested separately with an empty Python PATH.
This script is a reference-data generator, never an application dependency.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import subprocess
import sys


def main() -> None:
    if platform.python_implementation() != "CPython" or sys.version_info[:2] != (3, 14):
        raise SystemExit("This reference generator requires CPython 3.14")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--case", action="append", default=[], dest="cases")
    parser.add_argument("--ignore-syntax-warning", action="store_true", help="Record an explicit reference-only filter for intentional finally control-flow fixtures")
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[1]
    directory = root / "compiler/tests/fixtures/compat_formatting"
    destination = root / "compiler/tests/fixtures/compat_formatting-python314.json"
    data = json.loads(destination.read_text(encoding="utf-8"))
    rows = {case["name"]: case for case in data["cases"]}
    names = args.cases or [source.stem for source in sorted(directory.glob("*.py"))]
    for name in names:
        source = directory / f"{name}.py"
        if not source.is_file() or source.parent.resolve() != directory.resolve():
            raise SystemExit(f"Unknown language fixture: {name}")
        text = source.read_text(encoding="utf-8").replace("\r\n", "\n")
        warning_filter = "ignore::SyntaxWarning" if args.ignore_syntax_warning else rows.get(name, {}).get("reference_warning_filter")
        reference_env = {**os.environ, "PYTHONIOENCODING": "utf-8"}
        if warning_filter:
            if warning_filter != "ignore::SyntaxWarning":
                raise SystemExit(f"Unexpected reference warning filter: {warning_filter}")
            reference_env["PYTHONWARNINGS"] = warning_filter
        result = subprocess.run(
            [sys.executable, str(source)], capture_output=True, text=True,
            encoding="utf-8", timeout=30,
            env=reference_env,
        )
        if result.returncode or result.stderr:
            raise SystemExit(f"Reference failed for {name}: {result.stderr}")
        rows[name] = {
            "name": name,
            "source_sha256": hashlib.sha256(text.encode("utf-8")).hexdigest(),
            "stdout": result.stdout.replace("\r\n", "\n"),
        }
        if warning_filter:
            rows[name]["reference_warning_filter"] = warning_filter
    data["reference_version"] = sys.version
    data["cases"] = list(rows.values())
    destination.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(f"Regenerated {len(names)} CPython source goldens ({len(rows)} total)")


if __name__ == "__main__":
    main()
