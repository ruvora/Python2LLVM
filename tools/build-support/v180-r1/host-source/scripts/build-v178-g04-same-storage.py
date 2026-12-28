"""Build a G04 control using the released candidate's codecs and native storage."""

import argparse
from hashlib import file_digest
import json
import os
from pathlib import Path
import re
import subprocess


ROOT = Path(__file__).resolve().parents[1]
ENDPOINT = re.compile(
    r"^define internal \{ ptr, i32, i32 \} @pyr_fn_0_create_item"
    r"\(i64 %0, ptr %1, \{ i8, \{ ptr, i64, i64, i64, ptr \} \} %2\)"
    r"(?P<attrs> [^\n{]+)? \{\n(?P<body>.*?)^\}", re.M | re.S
)
LABELS = re.compile(r"^define internal void @pyr_native_record_fields_list_0_1_0\(ptr %0\)", re.M)
ORDER_SOURCE = "6dfb18a8c26180f3a960dd807110949e9353f7aef20f0c860601c12307c05704"


def sha(path):
    with path.open("rb") as file:
        return file_digest(file, "sha256").hexdigest()


def run(*command, **kwargs):
    subprocess.run(command, check=True, **kwargs)


def replace_endpoint(ir, witness):
    match, = list(ENDPOINT.finditer(ir))
    body = match["body"]
    assert body.count("call ptr @malloc(i64 200)") == 1
    assert body.count("call void @pyr_native_list_retain") == 2
    assert '@string.literal = private unnamed_addr constant [13 x i8] c"must-not-leak"' in ir
    attrs = match["attrs"] or ""
    new = """
define internal { ptr, i32, i32 } @pyr_fn_0_create_item(i64 %id, ptr %item, { i8, { ptr, i64, i64, i64, ptr } } %q)ATTRS {
entry:
  %query = alloca { i8, { ptr, i64, i64, i64, ptr } }, align 8
  %result = alloca ptr, align 8
  store { i8, { ptr, i64, i64, i64, ptr } } %q, ptr %query, align 8
  %status = call i32 @pyr_g04_rust_order(i64 %id, ptr %item, ptr %query, ptr %result)
  %ptr = load ptr, ptr %result, align 8
  %value = insertvalue { ptr, i32, i32 } zeroinitializer, ptr %ptr, 0
  %checked = insertvalue { ptr, i32, i32 } %value, i32 %status, 1
  %ok = icmp eq i32 %status, 0
  %loc = select i1 %ok, i32 0, i32 68
  %final = insertvalue { ptr, i32, i32 } %checked, i32 %loc, 2
  ret { ptr, i32, i32 } %final
}

declare i32 @pyr_g04_rust_order(i64, ptr, ptr, ptr)
@pyr_g04_drop_labels = alias void (ptr), ptr @pyr_native_record_fields_list_0_1_0
""".strip().replace("ATTRS", attrs)
    assert len(LABELS.findall(ir)) == 1
    transformed = ir[:match.start()] + new + ir[match.end():]
    if witness:
        transformed += "\ndeclare ptr @pyr_g04_allocate(i64)\n"
    return transformed


def compile_ir(path, output, sanitize):
    run("opt-19", "-passes=verify", "-disable-output", path)
    if sanitize:
        instrumented = path.with_suffix(".asan.ll")
        run("opt-19", "-passes=asan", "-S", path, "-o", instrumented)
        path = instrumented
    run("llc-19", "-O2", "-relocation-model=pic", "-filetype=obj", path, "-o", output)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("host", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--witness", action="store_true",
                        help="build both Native and Rust ASan allocation-failure witnesses")
    args = parser.parse_args()
    original = json.loads((args.candidate / "build.json").read_bytes())
    assert sha(args.candidate / "app") == original["elf"]
    assert sha(args.host) == original["host"]
    assert sha(ROOT / "compat/web/apps/fastapi_reference/app.py") == original["source"] == ORDER_SOURCE
    objects = [Path(path) for path in original["objects"]]
    for path in objects:
        assert sha(path) == original["objects"][str(path)]
    order, = [path for path in objects if path.parent.name == "order" and path.name == "app-http.o"]
    args.out.mkdir(parents=True, exist_ok=False)
    ir = order.with_name("app.ll").read_text()
    original_obj = args.out / "original.o"
    compile_ir(order.with_name("app.ll"), original_obj, args.witness)
    assert sha(original_obj) == sha(order), "LLVM input does not reproduce the frozen guest object"
    variant = args.out / "order.ll"
    variant.write_text(replace_endpoint(ir, args.witness))
    rust_object = args.out / "rust.o"
    rust = ROOT / "benchmarks/web/v178_order_same_storage.rs"
    rust_args = ["--cfg", "g04_fault_witness", "-Zsanitizer=address"] if args.witness else []
    run("rustc", "--edition=2024", "--crate-type=lib", "--emit=obj", "-Copt-level=2", "-Cpanic=abort",
        "-Crelocation-model=pic", *rust_args, rust, "-o", rust_object,
        env=dict(os.environ, RUSTC_BOOTSTRAP="1") if args.witness else None)
    order_object = args.out / "order.o"
    compile_ir(variant, order_object, args.witness)
    out = args.out / "app"
    flags = ["-fsanitize=address,undefined", "-static-libasan", "-static-libubsan", "-no-pie"] if args.witness else []
    extra = [args.out / "fault.o"] if args.witness else []
    if args.witness:
        run("cc", "-O2", "-fPIC", "-c", ROOT / "benchmarks/web/v178_order_alloc_witness.c", "-o", extra[0])
    run("cc", "-Wl,--gc-sections", *flags, *[order_object if path == order else path for path in objects],
        rust_object, *extra, args.host, "-ldl", "-lpthread", "-lm", "-o", out)
    proof = {"elf": sha(out), "native_elf": original["elf"], "host": original["host"],
             "source": original["source"], "unchanged_objects": {str(p): sha(p) for p in objects if p != order},
             "order_ir": sha(order.with_name("app.ll")), "native_order_object": sha(order),
             "rust_order_object": sha(order_object), "rust_source": sha(rust), "rust_object": sha(rust_object)}
    if args.witness:
        reference = args.out / "native-witness.ll"
        match, = list(ENDPOINT.finditer(ir))
        changed = match[0].replace("call ptr @malloc(i64 200)", "call ptr @pyr_g04_allocate(i64 200)")
        reference.write_text(ir[:match.start()] + changed + ir[match.end():] + "\ndeclare ptr @pyr_g04_allocate(i64)\n")
        fault_object = args.out / "native-witness.o"
        compile_ir(reference, fault_object, True)
        native = args.out / "native"
        run("cc", "-Wl,--gc-sections", *flags, *[fault_object if path == order else path for path in objects],
            *extra, args.host, "-ldl", "-lpthread", "-lm", "-o", native)
        proof["native_witness_elf"] = sha(native)
    (args.out / "build.json").write_text(json.dumps(proof, indent=2) + "\n")


if __name__ == "__main__":
    main()
