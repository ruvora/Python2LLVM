"""Generate CPython 3.14 arithmetic answers for native AOT regression tests."""
import json
import operator
from pathlib import Path
import platform
import random
import struct
import sys

if platform.python_implementation() != "CPython" or sys.version_info[:2] != (3, 14):
    raise SystemExit("This oracle requires CPython 3.14")
ROOT = Path(__file__).resolve().parents[1]
OPS = {"TrueDivide": operator.truediv, "FloorDivide": operator.floordiv, "Modulo": operator.mod,
       "Power": operator.pow, "LeftShift": operator.lshift, "RightShift": operator.rshift,
       "BitOr": operator.or_, "BitAnd": operator.and_, "BitXor": operator.xor}

def encode(value):
    kind = type(value).__name__
    return {"kind": kind, "value": value if kind == "str" else repr(value)}

rows = []
def case(op, left, right):
    row = {"op": op, "left": encode(left), "right": encode(right)}
    try:
        result = OPS[op](left, right)
        row["output"] = encode(result)
        if type(result) is float:
            row["bits"] = struct.pack(">d", result).hex()
    except Exception as error:
        row.update(error=type(error).__name__, message=str(error))
    rows.append(row)

for left in [-17, -1, 0, 1, 17, 2**100 + 3]:
    for right in [-7, -1, 0, 1, 7]:
        for op in ["TrueDivide", "FloorDivide", "Modulo", "BitOr", "BitAnd", "BitXor"]:
            case(op, left, right)
for left in [-0.0, 0.0, -5.25, 1.25, 1e-8, 1e20, float('inf'), float('nan')]:
    for right in [-3.0, -0.0, 0.0, 3.0, float('inf'), -float('inf')]:
        for op in ["TrueDivide", "FloorDivide", "Modulo"]:
            case(op, left, right)
for left in [False, True]:
    for right in [False, True]:
        for op in ["BitAnd", "BitOr", "BitXor"]:
            case(op, left, right)
for left in [-17, 0, 17, 2**100]:
    for right in [-1, 0, 7, 1000, 2**100]:
        case("RightShift", left, right)
        if right < 2000:
            case("LeftShift", left, right)
for left in [-3, -1, 0, 1, 3]:
    for right in [-3, 0, 1, 7, 100]:
        case("Power", left, right)
random_source = random.Random(20261211)
for _ in range(150):
    left = random_source.getrandbits(random_source.randrange(1, 2200))
    right = random_source.getrandbits(random_source.randrange(1, 2200)) or 1
    if random_source.randrange(2): left = -left
    if random_source.randrange(2): right = -right
    case("TrueDivide", left, right)
for exponent in [-1076, -1075, -1074, -1023, -1022, 1022, 1023, 1024]:
    left, right = (1 << exponent, 1) if exponent >= 0 else (1, 1 << -exponent)
    case("TrueDivide", left, right)
    case("TrueDivide", -left, right)
destination = ROOT / 'web-compat-runtime/tests/fixtures/arithmetic-python314.json'
destination.write_text(json.dumps(dict(reference_version=sys.version, cases=rows), indent=2) + '\n', encoding='utf8')
print(f'{len(rows)} arithmetic cases -> {destination}')
