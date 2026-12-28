"""Developer-only CPython 3.14.8 reference for native primitive-key sorted."""
import argparse
import json
from pathlib import Path
import random
import struct
import sys

assert sys.version_info[:3] == (3, 14, 8), sys.version


def encode(value):
    if isinstance(value, bool):
        return ["bool", value]
    if isinstance(value, int):
        return ["int", str(value)]
    if isinstance(value, float):
        return ["float", struct.pack(">d", value).hex()]
    if isinstance(value, bytes):
        return ["bytes", value.hex()]
    return ["str", value]


rng = random.Random(0x50_7275_7374)
inputs = [
    [], [1], [True, 1, 1.0, False, 0, -0.0, 0.0, 2, 2.0],
    [2**200, float("inf"), -2**200, -float("inf"), 3.5, -0.5, True],
    [2**53 + 1, float(2**53), -(2**53 + 1), float(-(2**53)), 2**53],
    ["한", "a", "🚀", "가", "", "a\0b", "a"],
    [b"a", b"", b"\xff", b"a\0", b"a"],
]
for _ in range(180):
    values = []
    for _ in range(rng.randrange(96)):
        kind = rng.randrange(4)
        if kind == 0:
            values.append(bool(rng.randrange(2)))
        elif kind == 1:
            values.append(rng.randrange(-(2**240), 2**240))
        elif kind == 2:
            values.append(rng.randrange(-8, 9))
        else:
            number = struct.unpack(">d", rng.getrandbits(64).to_bytes(8, "big"))[0]
            if number == number:
                values.append(number)
    inputs.append(values)
for _ in range(40):
    inputs.append(["".join(rng.choices("aAZ0한가🚀\0", k=rng.randrange(8))) for _ in range(rng.randrange(80))])
    inputs.append([rng.randbytes(rng.randrange(8)) for _ in range(rng.randrange(80))])
rows = [{"values": list(map(encode, values)), "reverse": reverse,
         "expected": list(map(encode, sorted(values, reverse=reverse)))}
        for values in inputs for reverse in (False, True)]
parser = argparse.ArgumentParser()
parser.add_argument("--output", type=Path, default=Path(__file__).with_name("fixtures") / "sorting_cpython314.json")
args = parser.parse_args()
args.output.write_text(json.dumps({"reference": sys.version, "runtime_python_dependency": False, "cases": rows}, ensure_ascii=False, indent=2) + "\n", encoding="utf-8", newline="\n")
print(f"{len(rows)} CPython primitive sorting rows")
