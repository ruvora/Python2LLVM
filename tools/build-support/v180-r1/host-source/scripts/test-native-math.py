"""Separate CPython 3.14 oracle for native math; never a runtime dependency."""
import argparse
import hashlib
import json
import math
from pathlib import Path
import random
import struct
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
UNARY = "floor ceil trunc modf frexp isfinite isinf isnan fabs sqrt cbrt exp exp2 expm1 log log2 log10 log1p sin cos tan asin acos atan sinh cosh tanh asinh acosh atanh degrees radians".split()
TRANSCENDENTAL = set("cbrt exp exp2 expm1 log log2 log10 log1p sin cos tan asin acos atan atan2 sinh cosh tanh asinh acosh atanh degrees radians pow hypot".split())

def bits(value):
    return struct.pack(">d", value).hex()

def encode(value):
    if type(value) is bool:
        return {"bool": value}
    if type(value) is int:
        return {"int": str(value)}
    if type(value) is float:
        return {"float": bits(value)}
    if type(value) is tuple:
        return {"tuple": [encode(value) for value in value]}
    if type(value) is str:
        return {"str": value}
    return {"none": True}

def ordered(value):
    word = int(value, 16)
    return (1 << 64) - word if word >> 63 else word + (1 << 63)

def compare(expected, observed, tolerance):
    if expected == observed:
        return True, 0
    if not isinstance(expected, dict) or not isinstance(observed, dict):
        return False, None
    if set(expected) != set(observed):
        return False, None
    if "value" in expected:
        return compare(expected["value"], observed["value"], tolerance)
    if "tuple" in expected:
        left, right = expected["tuple"], observed["tuple"]
        if len(left) != len(right):
            return False, None
        pairs = [compare(x, y, tolerance) for x, y in zip(left, right)]
        return all(x[0] for x in pairs), max((x[1] or 0 for x in pairs), default=0)
    if "float" in expected:
        left = struct.unpack(">d", bytes.fromhex(expected["float"]))[0]
        right = struct.unpack(">d", bytes.fromhex(observed["float"]))[0]
        if math.isnan(left):
            return math.isnan(right), 0
        if not math.isfinite(left) or not math.isfinite(right) or left == 0 or right == 0:
            return False, None
        difference = abs(ordered(expected["float"]) - ordered(observed["float"]))
        return difference <= tolerance, difference
    return False, None

def corpus():
    rng = random.Random(3148)
    values = [0.0, -0.0, .5, -.5, 1.0, -1.0, 2.0, -2.0, 700., -700., 1000., -1000., math.inf, -math.inf, math.nan,
              5e-324, -5e-324, 2.2250738585072014e-308, 1.7976931348623157e308,
              0, 1, -1, True, False, 2**53+1, 10**1000, -(10**1000), "not real", None]
    values += [struct.unpack(">d", rng.randbytes(8))[0] for _ in range(80)]
    rows = [(name, (value,)) for name in UNARY for value in values]
    binary = [0.0, -0.0, 1., -1., .5, 2., -2., 1e-300, 1e300, math.inf, -math.inf, math.nan]
    for name in ["fmod", "copysign", "atan2", "pow", "log"]:
        rows += [(name, (a, b)) for a in binary for b in binary]
    for value in values:
        for exponent in [-1075, -1074, -1023, -1022, -969, -54, -1, 0, 1, 54, 969, 1023, 1024, 1075, 10**1000, -(10**1000), True, 1.0]:
            rows.append(("ldexp", (value, exponent)))
    for count in range(7):
        for _ in range(20):
            rows.append(("hypot", tuple(rng.choice(binary) for _ in range(count))))
    return rows

def main():
    assert sys.implementation.name == "cpython" and sys.version_info[:2] == (3, 14)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--native", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    assert not (args.output / "result.json").exists(), "Use a fresh evidence directory"
    rows, requests, expected = corpus(), [], []
    for name, values in rows:
        requests.append({"function": name, "arguments": [encode(value) for value in values]})
        try:
            expected.append({"value": encode(getattr(math, name)(*values))})
        except BaseException as error:
            expected.append({"error": type(error).__name__, "message": str(error)})
    result = subprocess.run([str(args.native.resolve())], input=json.dumps(requests), text=True, capture_output=True, encoding="utf8", timeout=60)
    assert result.returncode == 0, result.stderr
    observed = json.loads(result.stdout)
    assert len(observed) == len(rows)
    failures, maximum = [], {}
    for index, ((name, _), reference, actual) in enumerate(zip(rows, expected, observed)):
        tolerance = 4 if name in TRANSCENDENTAL else 0
        matched, ulps = compare(reference, actual, tolerance)
        if ulps is not None:
            maximum[name] = max(maximum.get(name, 0), ulps)
        if not matched:
            failures.append({"index": index, "request": requests[index], "reference": reference, "native": actual, "permitted_ulps": tolerance})
    files = {"requests.json": requests, "reference.json": expected, "observed.json": observed}
    for name, value in files.items():
        (args.output / name).write_text(json.dumps(value, indent=2) + "\n", encoding="utf8")
    report = {"Oracle": sys.version, "NativeSha256": hashlib.sha256(args.native.read_bytes()).hexdigest(), "Cases": len(rows), "Passed": len(rows)-len(failures), "Failed": len(failures), "MaximumObservedUlps": maximum,
              "Policy": "Errors/type/messages exact; finite transcendental results allow <=4 ULP for target libm. Other results, signed zeros and infinities exact; NaN payload/sign unspecified.", "Failures": failures}
    (args.output / "result.json").write_text(json.dumps(report, indent=2)+"\n", encoding="utf8")
    print(json.dumps({key: value for key, value in report.items() if key != "Failures"}, indent=2))
    for failure in failures[:10]:
        print(json.dumps(failure))
    raise SystemExit(bool(failures))

if __name__ == "__main__":
    main()
