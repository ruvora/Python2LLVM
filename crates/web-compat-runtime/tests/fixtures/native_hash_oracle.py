"""Developer-only CPython reference; never used by the native application."""
import json
from pathlib import Path
import struct
import sys

assert sys.version_info[:3] == (3, 14, 8), sys.version
assert sys.hash_info.width == 64

def decode(value):
    kind, payload = value
    if kind == "none": return None
    if kind == "bool": return payload
    if kind == "int": return int(payload)
    if kind == "float": return struct.unpack("!d", bytes.fromhex(payload))[0]
    if kind == "tuple": return tuple(map(decode, payload))
    if kind == "frozen": return frozenset(map(decode, payload))
    raise AssertionError(value)

values = [["none", None], ["bool", False], ["bool", True]]
for bits in [0, 1, 29, 30, 60, 61, 62, 63, 64, 100, 256, 1000]:
    for offset in [-1, 0, 1, 123]:
        for sign in [1, -1]:
            values.append(["int", str(sign * ((1 << bits) + offset))])
float_bits = [0, 1, 0x8000000000000000, 0x8000000000000001,
              0x3ff0000000000000, 0xbff0000000000000,
              0x3fe0000000000000, 0x0010000000000000,
              0x7fefffffffffffff, 0x7ff0000000000000, 0xfff0000000000000]
state = 0x879ab31cdef00122
for _ in range(128):
    state ^= (state << 13) & ((1 << 64) - 1)
    state ^= state >> 7
    state ^= (state << 17) & ((1 << 64) - 1)
    if (state >> 52) & 0x7ff != 0x7ff:
        float_bits.append(state)
values += [["float", f"{bits:016x}"] for bits in float_bits]
for kind in ["tuple", "frozen"]:
    for length in range(17):
        values.append([kind, [["int", str(n * n - 7)] for n in range(length)]])
        values.append([kind, [["tuple", [["none", None], ["int", str(n)]]]
                              for n in range(length)]])
values += [["tuple", [["bool", True], ["float", "3ff0000000000000"], ["int", "1"]]],
           ["frozen", [["bool", True], ["float", "3ff0000000000000"], ["int", "1"]]]]
rows = [{"value": value, "hash": str(hash(decode(value)))} for value in values]
output = {"python": sys.version, "hash_width": sys.hash_info.width,
          "reference": "CPython v3.14.8", "cases": rows}
path = Path(__file__).with_name("native_hash_cpython314.json")
path.write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")
print(f"wrote {len(rows)} CPython hash observations")
