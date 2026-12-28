"""Generate the native format utility oracle using CPython 3.14 only."""
import json
from pathlib import Path
import platform
import sys

if platform.python_implementation() != "CPython" or sys.version_info[:2] != (3, 14):
    raise SystemExit("This oracle requires CPython 3.14")

ROOT = Path(__file__).resolve().parents[1]
cases = []
values = [
    ("str", value, spec)
    for value in ["", "abc", "é🙂한", "a\n'\\", "𝄞e\u0301"]
    for spec in ["", "s", "8", "08", "<8", ">8", "^9", "*^9.2s", "🦀>7.1", ".0", ".2", "05s", "x", "+s", "=s", "zs", "#s", "_", ".s"]
]
values += [
    ("int", value, spec)
    for value in [0, 1, -17, 123456789012345678901234567890]
    for spec in ["", "d", "8", "08", "+08", "#012x", "#X", "b", "#_b", "o", "_", ",", "=+12", "^16", ".2f", ".3e", ".2g", "s", ".2d"]
]
values += [
    ("bool", value, spec)
    for value in [False, True]
    for spec in ["", "8", "08", "+", "^5", "b", ".2f"]
]
values += [
    ("float", value, spec)
    for value in [0.0, -0.0, 1.25, -12345.75, 1e-8, 1e20, float("inf"), float("nan")]
    for spec in ["", "f", ".2f", "+012.2f", "E", ".3g", "#g", ".0%", "_", ",.2f", "^16.2e", "d"]
]
for kind, value, spec in values:
    row = {"kind": kind, "value": repr(value) if kind != "str" else value, "spec": spec}
    try:
        row["output"] = format(value, spec)
    except Exception as error:
        row["error"] = type(error).__name__
        row["message"] = str(error)
    cases.append(row)
result = {"reference_version": sys.version, "scope": "format mini-language differential; native unsupported features are excluded explicitly", "cases": cases}
destination = ROOT / "web-compat-runtime/tests/fixtures/format-python314.json"
destination.parent.mkdir(parents=True, exist_ok=True)
destination.write_text(json.dumps(result, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
print(f"{len(cases)} format cases -> {destination}")
