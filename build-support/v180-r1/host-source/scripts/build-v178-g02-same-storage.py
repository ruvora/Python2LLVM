"""Retain the frozen cache plan and codecs, replacing its callbacks with Rust."""

import argparse
import json
from pathlib import Path
import re
import runpy


ROOT = Path(__file__).resolve().parents[1]
COMMON = runpy.run_path(str(ROOT / "scripts/build-v178-g04-same-storage.py"))
SHA, RUN, COMPILE = (COMMON[name] for name in ("sha", "run", "compile_ir"))
DEPENDENCY = re.compile(r"^define internal \{ i64, i32, i32 \} @pyr_fn_1_cached_dependency\(i64 %0\) \{\n.*?^\}", re.M | re.S)
REPLY = re.compile(r"^define internal i8 @pyr_fn_2_dependencies\(i64 %0, i64 %1, i64 %2, ptr %3\) \{\n.*?^\}", re.M | re.S)


def replace_callbacks(ir):
    matched, = list(DEPENDENCY.finditer(ir))
    assert "@llvm.sadd.with.overflow.i64(i64 %1, i64 1)" in matched[0]
    assert "i32 39, 2" in matched[0]
    assert len(re.findall(r"call .* @pyr_fn_1_cached_dependency\(", ir)) == 2
    matched_reply, = list(REPLY.finditer(ir))
    assert matched_reply[0].count("getelementptr inbounds { i64, i64, i64 }") == 3
    ir = DEPENDENCY.sub("""
define internal { i64, i32, i32 } @pyr_fn_1_cached_dependency(i64 %prior) {
entry:
  %out = alloca i64, align 8
  %status = call i32 @pyr_g02_rust_dependency(i64 %prior, ptr %out)
  %value = load i64, ptr %out, align 8
  %pair0 = insertvalue { i64, i32, i32 } zeroinitializer, i64 %value, 0
  %pair1 = insertvalue { i64, i32, i32 } %pair0, i32 %status, 1
  %ok = icmp eq i32 %status, 0
  %site = select i1 %ok, i32 0, i32 39
  %pair2 = insertvalue { i64, i32, i32 } %pair1, i32 %site, 2
  ret { i64, i32, i32 } %pair2
}

declare i32 @pyr_g02_rust_dependency(i64, ptr)
""".strip(), ir, count=1)
    return REPLY.sub("""
define internal i8 @pyr_fn_2_dependencies(i64 %first, i64 %second, i64 %third, ptr %out) {
entry:
  %result = tail call i8 @pyr_g02_rust_reply(i64 %first, i64 %second, i64 %third, ptr %out)
  ret i8 %result
}

declare i8 @pyr_g02_rust_reply(i64, i64, i64, ptr)
""".strip(), ir, count=1)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("host", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    original = json.loads((args.candidate / "build.json").read_bytes())
    assert SHA(args.candidate / "app") == original["elf"]
    assert SHA(args.host) == original["host"]
    assert SHA(ROOT / "compat/web/apps/fastapi_reference/app.py") == original["source"] == COMMON["ORDER_SOURCE"]
    objects = [Path(path) for path in original["objects"]]
    for path in objects:
        assert SHA(path) == original["objects"][str(path)]
    lookup, = [path for path in objects if path.parent.name == "lookups" and path.name == "app-http.o"]
    args.out.mkdir(parents=True)
    original_obj = args.out / "original.o"
    COMPILE(lookup.with_name("app.ll"), original_obj, False)
    assert SHA(original_obj) == SHA(lookup)
    ir = args.out / "lookups.ll"
    ir.write_text(replace_callbacks(lookup.with_name("app.ll").read_text()))
    guest = args.out / "lookups.o"
    COMPILE(ir, guest, False)
    rust = ROOT / "benchmarks/web/v178_dependencies_same_storage.rs"
    for role in ("app", "witness"):
        rust_obj = args.out / f"{role}.o"
        flags = ["--cfg", "g02_witness"] if role == "witness" else []
        RUN("rustc", "--edition=2024", "--crate-type=lib", "--emit=obj", "-Copt-level=2", "-Cpanic=abort",
            "-Crelocation-model=pic", *flags, rust, "-o", rust_obj)
        RUN("cc", "-Wl,--gc-sections", *[guest if path == lookup else path for path in objects],
            rust_obj, args.host, "-ldl", "-lpthread", "-lm", "-o", args.out / role)
    report = {"native_elf": original["elf"], "elf": SHA(args.out / "app"),
              "witness": SHA(args.out / "witness"), "rust_source": SHA(rust), "host": original["host"],
              "codec": SHA(lookup.with_name("app.ll"))}
    (args.out / "build.json").write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    main()
