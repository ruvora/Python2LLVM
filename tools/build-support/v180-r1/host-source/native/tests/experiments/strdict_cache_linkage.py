"""Check VerifiedMir provenance at the LLVM boundary and ELF-local TLS linkage."""

import argparse
import json
from pathlib import Path
import re
import subprocess


BODY = "abcdefghijklmnopqrstuvwxyz0123456789" * 3
CASES = {
    "scalar": ("print(int(input()) + 1)\n", b"2\n", b"3\n", False, False),
    "int-dict": (
        "k = int(input())\nd: dict[int, int] = {}\nd[k] = 3\nprint(d[k])\n",
        b"17\n", b"3\n", False, False,
    ),
    "string-only": (
        f"def own(s: str) -> str:\n    return s + \"#\"\nprint(own({BODY!r}))\n",
        b"", (BODY + "#\n").encode(), False, False,
    ),
    "static-range": (
        f"base = {BODY!r}\nd: dict[str, int] = {{}}\na = int(input())\n"
        "d[base[a:a+79]] = 3\nprint(d[base[a:a+79]])\n",
        b"2\n", b"3\n", True, True,
    ),
    "owned-range": (
        f"def own(s: str) -> str:\n    return s + \"#\"\n"
        f"k = own({BODY!r})\nd: dict[str, int] = {{}}\nd[k] = 3\nprint(d[k])\n",
        b"", b"3\n", True, False,
    ),
    "joined-range": (
        f"def pick(s: str, use_static: bool) -> str:\n    if use_static:\n        return {BODY!r}\n"
        "    return s + \"#\"\n"
        f"k = pick({BODY!r}, int(input()) != 0)\nd: dict[str, int] = {{}}\nd[k] = 3\nprint(d[k])\n",
        b"0\n", b"3\n", True, False,
    ),
}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=True)
    report = {}
    for name, (program, inputs, expected, has_tls, static_lookup) in CASES.items():
        src, binary = out / f"{name}.py", out / name
        src.write_text(program)
        subprocess.run([args.compiler.resolve(), "build", src, "-O2", "-o", binary], check=True)
        assert subprocess.check_output([binary], input=inputs) == expected
        ir = src.with_suffix(".opt.ll").read_text()
        calls = re.findall(r"\bcall i64 @(pyr_native_strdict_find\w*)\(", ir)
        assert ("pyr_native_strdict_find_static_parts" in calls) == static_lookup, (name, calls)
        if has_tls and not static_lookup:
            assert "pyr_native_strdict_find_parts" in calls, (name, calls)
        stable = re.findall(r"\bcall i32 @pyr_native_strdict_set\([^\n]*, i64 ([02]), ptr ", ir)
        if has_tls:
            assert stable and set(stable) == ({"2"} if static_lookup else {"0"}), (name, stable)
        elf = subprocess.check_output(["readelf", "-lW", binary], text=True)
        symbols = subprocess.check_output(["readelf", "-sW", binary], text=True)
        (out / f"{name}.readelf").write_text(elf + symbols)
        tls = re.findall(r"^\s+TLS\s+\S+\s+\S+\s+\S+\s+\S+\s+(0x[0-9a-f]+)", elf, re.M)
        assert [int(size, 16) for size in tls] == ([3072] if has_tls else []), (name, tls)
        assert ("static_hashes" in symbols) == has_tls
        report[name] = {"tls_bytes": 3072 if has_tls else 0, "calls": calls, "set_flags": stable}
    (out / "results.json").write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    main()
