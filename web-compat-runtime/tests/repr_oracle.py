"""Compare native container printing with the actual CPython 3.14 reference."""
import argparse
from datetime import datetime, timezone
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import unicodedata

ROOT = Path(__file__).resolve().parents[2]


def oracle():
    result = {}
    def emit(name, *values):
        result[name] = " ".join(str(value) for value in values)
    emit("top_level_str", "'top' raw", None, True, b"\xff")
    emit("literal_list", [1, "two", b"\xff"])
    emit("literal_tuple", (True, None))
    emit("numeric_key_alias", {True: "first", 1.0: "last"})
    emit("variadic_return", ((2, "three"), {"flag": True}))
    emit("unicode_quotes_escapes", ["'", '"', "'\"", "\\\n\r\t\0\x7f\x85\xa0\u200b\ue000\u0378\U0010ffff", "한글 e\u0301 😀", "\u1c89"])
    emit("all_bytes", [bytes(range(256))])
    emit("float_spelling", [1e-7, 1e20, 1e16, 1e15, 1e-4, -0.0, float("nan"), float("inf"), -float("inf")])
    emit("empty_tuple", ())
    emit("singleton_tuple", ("one",))
    emit("empty_list", [])
    emit("empty_dict", {})
    recursive = []; recursive.append(recursive)
    emit("self_list", recursive)
    recursive_dict = {}; recursive_dict["self"] = recursive_dict
    emit("self_dict", recursive_dict)
    values = []; pair = (values,); values.append(pair)
    emit("tuple_list_cycle", pair)
    emit("list_tuple_cycle", values)
    mapping = {}; values = [mapping]; mapping["loop"] = values
    emit("dict_list_cycle", mapping)
    child = ["alias"]
    emit("repeated_alias", [child, child])
    emit("ordered_dict_alias", {"first": child, None: -0.0, "last": child})
    emit("unicode_scalar_sample", [chr(code) for code in range(0, 0x110000, 257) if not 0xD800 <= code <= 0xDFFF])
    return result


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--native-exe", type=Path, required=True)
    parser.add_argument("--output", type=Path, default=ROOT / "target/web-compat/container-repr.json")
    args = parser.parse_args()
    assert sys.implementation.name == "cpython" and sys.version_info[:2] == (3, 14)
    assert unicodedata.unidata_version == "16.0.0"
    expected = oracle()
    process = subprocess.run([str(args.native_exe.resolve())], capture_output=True, check=True, timeout=60)
    # Decode explicitly to preserve CR/LF bytes in UTF-8 values. Corpus output has
    # one logical line per observation; embedded controls are repr-escaped.
    header, _, body = process.stdout.decode("utf-8").partition("\n")
    metadata = json.loads(header)
    lines = body.splitlines()
    native = dict(zip(expected, lines))
    differences = [key for key, value in expected.items() if native.get(key) != value]
    if len(lines) != len(expected):
        differences.append("output_line_count")
    paths = [Path(__file__), ROOT / "web-compat-runtime/src/ops.rs", ROOT / "web-compat-runtime/src/unicode_repr.rs", ROOT / "web-compat-runtime/tests/generate_unicode_repr.py", ROOT / "web-compat-runtime/examples/repr_corpus.rs"]
    result = dict(SchemaVersion=1, GeneratedAtUtc=datetime.now(timezone.utc).isoformat(), Python=sys.version, UnicodeDataVersion=unicodedata.unidata_version, NativeBinary=str(args.native_exe.resolve()), NativeBinarySha256=sha(args.native_exe), ABI=metadata["abi_fingerprint"], SourceSha256={str(path.relative_to(ROOT)).replace("\\", "/"): sha(path) for path in paths}, Passed=len(expected)-len([x for x in differences if x in expected]), Failed=len(differences), Differences=differences, CPython=expected, Native=native, NativeFrameworkExecutionDemonstrated=False, Scope="Native primitive/list/tuple/dict print subset; Unicode scalar values with the CPython 3.14 UCD 16.0.0 printable table", Pending=["lone Unicode surrogates", "custom instance/type __str__/__repr__ dispatch", "full Python data model", "original FastAPI/Django native execution"])
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(result, ensure_ascii=False, indent=2)+"\n", encoding="utf-8")
    print(f"Container repr differential: {result['Passed']} passed, {result['Failed']} failed")
    if differences:
        print(json.dumps({key: dict(expected=expected.get(key), native=native.get(key)) for key in differences}, ensure_ascii=True, indent=2))
    raise SystemExit(bool(differences))


if __name__ == "__main__":
    main()
