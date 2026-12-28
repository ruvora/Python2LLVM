"""Developer-only CPython format oracle; no application/runtime import path."""
import json
import marshal
from pathlib import Path
import struct
import sys

assert sys.version_info[:3] == (3, 14, 8), sys.version

def decode(node):
    kind, value = node
    if kind == "none": return None
    if kind == "bool": return value
    if kind == "int": return int(value)
    if kind == "float": return struct.unpack("<d", bytes.fromhex(value))[0]
    if kind == "str": return value
    if kind == "bytes": return bytes.fromhex(value)
    if kind == "tuple": return tuple(map(decode, value))
    if kind == "list": return list(map(decode, value))
    if kind == "dict": return {decode(k): decode(v) for k, v in value}
    raise AssertionError(node)

def normalize(value):
    if value is None: return ["none", None]
    if isinstance(value, bool): return ["bool", value]
    if isinstance(value, int): return ["int", str(value)]
    if isinstance(value, float): return ["float", struct.pack("<d", value).hex()]
    if isinstance(value, str): return ["str", value]
    if isinstance(value, bytes): return ["bytes", value.hex()]
    if isinstance(value, tuple): return ["tuple", list(map(normalize, value))]
    if isinstance(value, list): return ["list", list(map(normalize, value))]
    if isinstance(value, dict): return ["dict", [[normalize(k), normalize(v)] for k, v in value.items()]]
    raise AssertionError(type(value))

def data_wire(node, version, refs):
    """Independent finite wire plan, checked by actual CP marshal.loads.

    This is a developer oracle, not evidence that the Rust file was compiled.
    The Rust vectors subsequently check these accepted bytes and CP dumps.
    """
    kind, value = node
    flag = 0
    if kind in ("str", "bytes", "tuple", "list", "dict") and version >= 3:
        identity = id(node)
        if identity in refs: return b"r" + struct.pack("<i", refs[identity])
        refs[identity] = len(refs)
        flag = 128
    def tag(char): return bytes([ord(char) | flag])
    if kind == "none": return b"N"
    if kind == "bool": return b"T" if value else b"F"
    if kind == "int":
        value = int(value)
        if -(1 << 31) <= value < (1 << 31): return b"i" + struct.pack("<i", value)
        sign = -1 if value < 0 else 1
        value = abs(value)
        digits = []
        while value:
            digits.append(value & 32767)
            value >>= 15
        return b"l" + struct.pack("<i", sign * len(digits)) + b"".join(struct.pack("<H", d) for d in digits)
    if kind == "float":
        number = decode(node)
        if version >= 2: return b"g" + bytes.fromhex(value)
        # Rust scientific formatting keeps 17 digits after the decimal; the
        # equivalent Python plan is valid CP float syntax, including inf/nan.
        text = format(number, ".17e").encode()
        return b"f" + bytes([len(text)]) + text
    if kind in ("str", "bytes"):
        data = value.encode("utf-8") if kind == "str" else bytes.fromhex(value)
        return tag("u" if kind == "str" else "s") + struct.pack("<i", len(data)) + data
    if kind in ("tuple", "list"):
        return tag("(" if kind == "tuple" else "[") + struct.pack("<i", len(value)) + b"".join(data_wire(n, version, refs) for n in value)
    if kind == "dict":
        return tag("{") + b"".join(data_wire(k, version, refs) + data_wire(v, version, refs) for k, v in value) + b"0"
    raise AssertionError(kind)

values = [["none", None], ["bool", False], ["bool", True]]
values += [["int", str(n)] for n in [0, -1, 1, -(1 << 31), (1 << 31)-1, 1 << 31, -(1 << 63), (1 << 100)+123, -(1 << 256)]]
values += [["float", struct.pack("<Q", n).hex()] for n in [0, 0x8000000000000000, 1, 0x3ff0000000000000, 0xbff8000000000000, 0x7fefffffffffffff, 0x7ff0000000000000, 0xfff0000000000000, 0x7ff8000000000001]]
values += [["str", s] for s in ["", "ascii", "\x00", "é漢🙂", "x" * 260]]
values += [["bytes", s] for s in ["", "00ff01", "616263"]]
values += [["tuple", []], ["list", []], ["dict", []],
           ["tuple", [["none", None], ["int", "17"], ["str", "payload"]]],
           ["list", [["tuple", [["bool", True]]], ["bytes", "abcd"]]],
           ["dict", [[["str", "a"], ["list", [["int", "4"]]]], [["int", "7"], ["tuple", [["none", None]]]]]]]
rows = []
for version in range(6):
    for node in values:
        source = decode(node)
        canonical = marshal.dumps(source, version)
        wire = data_wire(node, version, {})
        assert normalize(marshal.loads(wire)) == normalize(marshal.loads(canonical))
        # Scientific exponent spellings are platform-formatter details. Native
        # writer equality is asserted only for non-legacy-float cases.
        def has_float(n):
            if n[0] == "float": return True
            if n[0] in ("tuple", "list"): return any(map(has_float, n[1]))
            if n[0] == "dict": return any(has_float(k) or has_float(v) for k, v in n[1])
            return False
        rows.append({"version": version, "value": node, "cp_hex": canonical.hex(),
                     "native_plan_hex": None if version < 2 and has_float(node) else wire.hex(),
                     "decoded": normalize(marshal.loads(canonical))})
bad_rows = []
for raw in [b"", b"i", b"?", b"0", b"r\0\0\0\0", b")\1\x30", b"[\1\0\0\0\x30", b"(\xff\xff\xff\xff", b"l\1\0\0\0\0\0"]:
    try: marshal.loads(raw)
    except Exception as error:
        bad_rows.append({"hex": raw.hex(), "type": type(error).__name__, "message": str(error)})
    else: raise AssertionError(raw)
alias = []
shared = [1, 2]
encoded = marshal.dumps((shared, shared), 5)
decoded = marshal.loads(encoded)
assert decoded[0] is decoded[1]
alias.append({"hex": encoded.hex(), "same": True})
buffer = bytearray(marshal.dumps(17, 2))
buffer_events = []
class Flag:
    def __bool__(self):
        buffer[1] = 29
        try: buffer.append(0)
        except BufferError: buffer_events.append("resize_locked")
        return True
buffer_value = marshal.loads(buffer, allow_code=Flag())
assert buffer_value == 29 and buffer_events == ["resize_locked"]
output = {"python": sys.version, "version": marshal.version, "cases": rows,
          "errors": bad_rows, "aliases": alias,
          "mutable_buffer_callback": {"value": buffer_value, "events": buffer_events},
          "wire_plan_verified_by": "actual CPython marshal.loads; Rust source still unbuilt"}
path = Path(__file__).with_name("native_marshal_cpython314.json")
path.write_text(json.dumps(output, indent=2, ensure_ascii=True) + "\n", encoding="utf-8")
print(f"CP marshal: {len(rows)} data rows, {len(bad_rows)} errors, {len(alias)} alias")
