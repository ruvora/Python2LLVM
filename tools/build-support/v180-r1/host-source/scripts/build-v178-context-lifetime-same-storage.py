"""Relink the frozen guest with one explicitly scoped Rust control."""

import argparse
import json
from pathlib import Path
import re
import runpy


ROOT = Path(__file__).resolve().parents[1]
COMMON = runpy.run_path(str(ROOT / "scripts/build-v178-g04-same-storage.py"))
SHA, RUN, COMPILE = (COMMON[name] for name in ("sha", "run", "compile_ir"))


def replace_wrapper(ir, name, args, call):
    wrapper = re.compile(rf"^define i32 @{name}\([^\n]*\) \{{\n.*?^\}}", re.M | re.S)
    ir, count = wrapper.subn(f"define i32 @{name}({args}) {{\n  %status = {call}\n  ret i32 %status\n}}", ir)
    assert count == 1, name
    return ir


def rewrite(ir, gate):
    if gate == "G01":
        assert "@json.schema.3 = private constant [2 x" in ir
        assert "@malloc(i64 48)" in ir and "@malloc(i64 88)" in ir
        return replace_wrapper(ir, "pyr_http_a3_context_reply", "ptr %data, i64 %len, ptr %out",
                               "tail call i32 @pyr_g01_rust_reply(ptr %data, i64 %len, ptr @json.schema, "
                               "ptr @json.schema.3, ptr %out)") + "\ndeclare i32 @pyr_g01_rust_reply(ptr, i64, ptr, ptr, ptr)\n"
    assert "@malloc(i64 96)" in ir and "@string.literal.11 = private" in ir
    for action, callback in enumerate(("open", "stop", "release", "error", "enter", "function_exit")):
        ir = replace_wrapper(ir, f"pyr_life_{callback}", "i8 %trace, ptr %out",
                             f"tail call i32 @pyr_g06_rust_scope(i8 %trace, ptr %out, i8 {action})")
    ir = replace_wrapper(ir, "pyr_life_prepare", "i64 %generation, i8 %trace, ptr %out",
                         "tail call i32 @pyr_g06_rust_reply(i64 %generation, i8 %trace, ptr %out, "
                         "ptr @json.schema, ptr @string.literal.10, ptr @string.literal.11)")
    return ir + "\ndeclare i32 @pyr_g06_rust_scope(i8, ptr, i8)\ndeclare i32 @pyr_g06_rust_reply(i64, i8, ptr, ptr, ptr, ptr)\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("host", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--gate", choices=["G01", "G06"], required=True)
    args = parser.parse_args()
    original = json.loads((args.candidate / "build.json").read_bytes())
    assert SHA(args.candidate / "app") == original["elf"]
    assert SHA(args.host) == original["host"]
    assert SHA(ROOT / "compat/web/apps/fastapi_reference/app.py") == original["source"] == COMMON["ORDER_SOURCE"]
    objects = [Path(path) for path in original["objects"]]
    for path in objects:
        assert SHA(path) == original["objects"][str(path)]
    context = args.gate == "G01"
    group, name = ("context", "app.o") if context else ("lifetime", "app-http.o")
    guest, = [path for path in objects if path.parent.name == group and path.name == name]
    args.out.mkdir(parents=True)
    source_ir = guest.with_name("app.ll")
    rebuilt = args.out / "original.o"
    COMPILE(source_ir, rebuilt, False)
    assert SHA(rebuilt) == SHA(guest), "LLVM input must reproduce the frozen object"
    ir = args.out / "replacement.ll"
    ir.write_text(rewrite(source_ir.read_text(), args.gate))
    replacement = args.out / "replacement.o"
    COMPILE(ir, replacement, False)
    rust = ROOT / "benchmarks/web/v178_context_lifetime_same_storage.rs"
    rust_obj = args.out / "rust.o"
    RUN("rustc", "--edition=2024", "--crate-type=lib", "--emit=obj", "-Copt-level=2", "-Cpanic=abort",
        "-Crelocation-model=pic", rust, "-o", rust_obj)
    link = [replacement if path == guest else path for path in objects]

    def build(paths, output):
        RUN("cc", "-Wl,--gc-sections", *paths, rust_obj, args.host, "-ldl", "-lpthread", "-lm", "-o", output)

    build(link, args.out / "app")
    report = {"gate": args.gate, "native_elf": original["elf"], "elf": SHA(args.out / "app"),
              "rust_source": SHA(rust), "rust_object": SHA(rust_obj), "host": original["host"],
              "frozen_guest": SHA(guest), "guest": SHA(replacement)}
    if context:
        timer, = [path for path in objects if path.parent == guest.parent and path.name == "timer.o"]
        timer_ir = timer.with_suffix(".ll").read_text()
        assert timer_ir.count("ret i64 1000\n") == 1
        slow_ir, slow = args.out / "timer.ll", args.out / "timer.o"
        slow_ir.write_text(timer_ir.replace("ret i64 1000\n", "ret i64 350000\n"))
        COMPILE(slow_ir, slow, False)
        host_source = ROOT / "web-runtime/native-http/http_a3_context.c"
        source = host_source.read_text()
        assert source.count("if (trace)") == 3
        traced = args.out / "traced-context.c"
        traced.write_text(source.replace("if (trace)", 'if (getenv("PYR_HTTP_A3_TRACE"))'))
        traced_obj = traced.with_suffix(".o")
        RUN("cc", "-O2", "-DPYR_HTTP_COMPONENT", "-I", host_source.parent, "-c", traced, "-o", traced_obj)
        build([*[slow if path == timer else path for path in link], traced_obj], args.out / "witness")
        report["witness"] = SHA(args.out / "witness")
        report["witness_timer"] = SHA(slow)
        report["witness_trace_object"] = SHA(traced_obj)
    (args.out / "build.json").write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    main()
