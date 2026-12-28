"""Build A7-B controls and isolate the repeated-load inventory fixture."""

import argparse
import json
from pathlib import Path
import re
import runpy


ROOT = Path(__file__).resolve().parents[1]
COMMON = runpy.run_path(str(ROOT / "scripts/build-v178-g04-same-storage.py"))
SHA, RUN, COMPILE = (COMMON[name] for name in ("sha", "run", "compile_ir"))


def replace(ir, symbol, result, args, preamble, call, loc):
    function = re.compile(rf"^define internal {re.escape(result)} @{symbol}\([^\n]*\) \{{\n.*?^\}}", re.M | re.S)
    value_type = result[2:].split(",", 1)[0]
    bridge = f"""define internal {result} @{symbol}({args}) {{
entry:
  %out = alloca {value_type}, align 8
{preamble}  %status = {call}
  %value = load {value_type}, ptr %out, align 8
  %return_value = insertvalue {result} zeroinitializer, {value_type} %value, 0
  %checked = insertvalue {result} %return_value, i32 %status, 1
  %ok = icmp eq i32 %status, 0
  %site = select i1 %ok, i32 0, i32 {loc}
  %answer = insertvalue {result} %checked, i32 %site, 2
  ret {result} %answer
}}"""
    ir, count = function.subn(bridge, ir)
    assert count == 1, symbol
    return ir


def callbacks(ir):
    key = "{ ptr, i64, i64, i64, ptr }"
    ptr = "{ ptr, i32, i32 }"
    ir = replace(ir, "pyr_fn_0_visit", "{ i64, i32, i32 }", "i64 %prior", "",
                 "call i32 @pyr_a7b_rust_visit(i64 %prior, ptr %out)", 54)
    ir = replace(ir, "pyr_fn_2_stock_snapshot", ptr, f"{key} %sku, ptr %inventory, ptr %key_error",
                 f"  %sku_slot = alloca {key}, align 8\n  store {key} %sku, ptr %sku_slot, align 8\n",
                 "call i32 @pyr_a7b_rust_snapshot(ptr %sku_slot, ptr %inventory, ptr %out)", 61)
    visits = "i64 %first, i64 %second, i64 %fresh"
    ir = replace(ir, "pyr_fn_3_get_stock", ptr, f"ptr %item, {visits}", "",
                 f"call i32 @pyr_a7b_rust_stock(ptr %item, {visits}, ptr %out)", 65)
    ir = replace(ir, "pyr_fn_4_submit_reservation", ptr, f"ptr %payload, ptr %inventory, {visits}, ptr %key_error", "",
                 f"call i32 @pyr_a7b_rust_reserve(ptr %payload, ptr %inventory, {visits}, ptr %out)", 73)
    return ir + """
declare i32 @pyr_a7b_rust_visit(i64, ptr)
declare i32 @pyr_a7b_rust_snapshot(ptr, ptr, ptr)
declare i32 @pyr_a7b_rust_stock(ptr, i64, i64, i64, ptr)
declare i32 @pyr_a7b_rust_reserve(ptr, ptr, i64, i64, i64, ptr)
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("host", type=Path)
    parser.add_argument("--initial", type=int, default=5)
    parser.add_argument("--compact-link", action="store_true", help="one-off section removal experiment")
    parser.add_argument("--rust-source", type=Path, default=ROOT / "benchmarks/web/v178_stock_same_storage.rs")
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    original = json.loads((args.candidate / "build.json").read_bytes())
    assert SHA(args.candidate / "app") == original["elf"] and SHA(args.host) == original["host"]
    assert 0 < args.initial <= 8192
    args.out.mkdir(parents=True)
    inputs = ROOT / "compat/web/apps/stock_reservation"
    sources = args.out / "stock_reservation"
    sources.mkdir()
    (sources / "__init__.py").write_text("")
    for name, digest in original["sources"].items():
        source = inputs / name
        assert SHA(source) == digest
        copy = source.read_bytes()
        if name == "app.py":
            assert copy.count(b'{"notebook": 5}') == 1
            copy = copy.replace(b'{"notebook": 5}', f'{{"notebook": {args.initial}}}'.encode())
        (sources / name).write_bytes(copy)
    input_ir = args.candidate / "app.ll"
    rebuilt = args.out / "original.o"
    COMPILE(input_ir, rebuilt, False)
    assert SHA(rebuilt) == SHA(args.candidate / "app-http.o")
    ir = input_ir.read_text()
    initial = "@pyr_native_strdict_set(ptr %dict, ptr %key.temporary, i64 {initial}, i64 2, ptr null)"
    assert ir.count(initial.format(initial=5)) == 1
    ir = ir.replace(initial.format(initial=5), initial.format(initial=args.initial))
    rust = args.rust_source.resolve()
    rust_obj = args.out / "stock-rust.o"
    RUN("rustc", "--edition=2024", "--crate-type=lib", "--emit=obj", "-Copt-level=2", "-Cpanic=abort",
        "-Crelocation-model=pic", rust, "-o", rust_obj)
    support = sorted(args.candidate.glob("leaf.*.o"))
    flags = ["-Wl,--gc-sections"] if args.compact_link else []
    for name, code, extra in (("native", ir, []), ("same_storage", callbacks(ir), [rust_obj])):
        arm = args.out / f"{name}.ll"
        arm.write_text(code)
        obj = arm.with_suffix(".o")
        COMPILE(arm, obj, False)
        RUN("cc", *flags, obj, *support, *extra, args.host, "-ldl", "-lpthread", "-lm", "-o", args.out / name)
    report = {"frozen_elf": original["elf"], "frozen_ir": SHA(input_ir), "host": original["host"],
              "initial_stock": args.initial, "sources": {name: SHA(sources / name) for name in original["sources"]},
              "rust_source": SHA(rust), "rust_object": SHA(rust_obj), "link_flags": flags,
              "elf": {name: SHA(args.out / name) for name in ("native", "same_storage")}}
    if args.initial == 5 and not args.compact_link:
        assert report["elf"]["native"] == original["elf"]
    (args.out / "build.json").write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    main()
