"""Use the independent 422 validator inside the frozen HTTP transport."""

import argparse
import json
from pathlib import Path
import re
import runpy
import subprocess


ROOT = Path(__file__).resolve().parents[1]
COMMON = runpy.run_path(str(ROOT / "scripts/build-v178-g04-same-storage.py"))
SHA, RUN = (COMMON[name] for name in ("sha", "run"))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("host", type=Path)
    parser.add_argument("--cargo-build", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args()
    original = json.loads((args.candidate / "build.json").read_bytes())
    assert SHA(args.candidate / "app") == original["elf"] and SHA(args.host) == original["host"]
    objects = [Path(path) for path in original["objects"]]
    for path in objects:
        assert SHA(path) == original["objects"][str(path)]
    members = subprocess.check_output(["ar", "t", args.host], text=True)
    serde, = set(re.findall(r"^(serde_json-[0-9a-f]+)\.serde_json\.", members, re.M))
    libraries = list((args.cargo_build / "release").rglob("*.rmeta"))
    deps = sorted({path.parent for path in libraries})
    serde_metadata, = [path for path in libraries if path.name == f"lib{serde}.rmeta"]
    args.out.mkdir(parents=True)
    validator = ROOT / "web-runtime/examples/v178_validation_rust.rs"
    helpers = ROOT / "web-runtime/src/native_http_a3.rs"
    abi = ROOT / "web-runtime/src/native_http_a1.rs"
    api = abi.read_text().split("const MAX_BODY:", 1)[1].split("#[repr(C)]\nstruct Header", 1)[0]
    api = "const MAX_BODY:" + api
    wire = "fn bytes_out" + helpers.read_text().split("fn bytes_out", 1)[1].split("\nfn error(", 1)[0]
    validate = "fn problem(" + validator.read_text().split("fn problem(", 1)[1].split("\nfn respond(", 1)[0]
    src = args.out / "validator.rs"
    src.write_text("use serde_json::{Value, json};\nuse std::{ffi::c_void, ptr, slice};\n"
                   "const INVALID: i32 = -1;\nconst NO_MEMORY: i32 = -3;\nconst OK: i32 = 0;\n"
                   + api + wire + validate + """
#[unsafe(no_mangle)]
unsafe extern "C" fn __wrap_pyr_http_a3_order_bind(path: *const Span, query: *const Span, body: *const Span,
                                                 output: *mut OwnedBytes) -> i32 {
    let (Some(path_span), Some(query_span), Some(body_span), Some(out)) =
        (unsafe { (path.as_ref(), query.as_ref(), body.as_ref(), output.as_mut()) }) else { return INVALID };
    *out = OwnedBytes::empty();
    let (Some(path_bytes), Some(_), Some(input)) =
        (unsafe { (path_span.bytes(MAX_BODY), query_span.bytes(MAX_BODY), body_span.bytes(MAX_BODY)) }) else {
            return INVALID;
        };
    let item = path_part(path_bytes);
    if item.is_empty() || item.contains('/') {
        return INVALID;
    }
    let errors = validate(&item, input);
    if errors.is_empty() {
        return INVALID;
    }
    let Ok(bytes) = serde_json::to_vec(&json!({"detail": errors})) else { return INVALID };
    match bytes_out(out, &bytes) {
        OK => 422,
        error => error,
    }
}
""")
    control = args.out / "validator.o"
    RUN("rustc", "--edition=2024", "--crate-type=lib", "--emit=obj", "-Copt-level=2", "-Cpanic=abort",
        "-Crelocation-model=pic", "-Awarnings", "--extern", f"serde_json={serde_metadata}",
        *[arg for root in deps for arg in ("-L", f"dependency={root}")], src, "-o", control)
    binary = args.out / "app"
    RUN("cc", "-Wl,--gc-sections,--wrap=pyr_http_a3_order_bind", *objects, control, args.host,
        "-ldl", "-lpthread", "-lm", "-o", binary)
    report = {"gate": "G05", "native_elf": original["elf"], "elf": SHA(binary), "host": original["host"],
              "rust_source": SHA(src), "validator": SHA(validator),
              "serde_json": SHA(serde_metadata.with_suffix(".rlib")), "rust_object": SHA(control)}
    (args.out / "build.json").write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    main()
