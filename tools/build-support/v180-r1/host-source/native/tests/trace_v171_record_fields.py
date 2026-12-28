"""Count executed retains, releases and allocator calls in stage 6 trace ELFs."""
from pathlib import Path
import json
import re
import subprocess
import sys

from benchmark_record_field_release import checked, sha


def add_hooks(source):
    helper = None
    split = []
    for line in source.splitlines():
        match = re.match(r"define internal void @pyr_native_(retain|release|record_fields_release_\d+)\(", line)
        if match:
            helper = match[1]
        elif line == "}":
            helper = None
        if helper is not None:
            if re.match(r"  store i64 %[-\w.]+, ptr %[-\w.]+", line):
                split.append(f"  call void @pyr_v171_owner_event(i32 {int(helper != 'retain')})")
            if helper != "retain" and line.startswith("last:"):
                split.extend((line, "  call void @pyr_v171_owner_event(i32 2)"))
                continue
            if helper != "retain" and line.startswith("  call void @free("):
                split.extend((line, "  call void @pyr_v171_owner_event(i32 3)"))
                continue
        split.append(line)
    ir = "\n".join(split)
    # Dict lookups acquire an independent owner with an inline saturation test.
    ir = re.sub(r"^(record\.acquire\d*:.*\n(?:  [^\n]+\n)*?)(  store i64 %[-\w.]+, ptr %[-\w.]+, align 8)$",
                r"\1  call void @pyr_v171_owner_event(i32 0)\n\2", ir, flags=re.M)
    return ir + "\ndeclare void @pyr_v171_owner_event(i32)\n"


def main():
    build, output = map(Path, sys.argv[1:])
    root = Path(__file__).resolve().parents[1]
    output.mkdir(parents=True, exist_ok=True)
    manifest = json.loads((build / "built.json").read_bytes())
    objects = []
    for source, flags in {
        "list": [],
        "record_list": ["-DPYR_RECORD_DICT_MEASURE"],
        "dict": ["-DPYR_DICT_RECORD_VALUES", "-DPYR_DICT_COMPOUND_VALUES", "-DPYR_RECORD_DICT_MEASURE"],
        "strdict": ["-DPYR_STRDICT_RECORD_VALUES", "-DPYR_STRDICT_NO_STATIC_HASH", "-DPYR_RECORD_DICT_MEASURE"],
        "string": [],
        "ref_list": [],
    }.items():
        obj = output / f"{source}-trace.o"
        checked(["cc", "-O2", "-ffunction-sections", *flags, "-c",
                 root / f"src/backend/{source}_support.c", "-o", obj])
        objects.append(obj)
    report = {"compiler_sha256": manifest["compiler_sha256"], "cases": {}}
    for case, built in manifest["cases"].items():
        elf = build / case / "native"
        assert sha(elf) == built["elfs"]["native"]
        source = build / case / "native.ll"
        ir = output / f"{case}.ll"
        ir.write_text(add_hooks(source.read_text()))
        optimized, obj, executable = [output / f"{case}{ext}" for ext in (".bc", ".o", "")]
        checked(["opt-19", "-passes=default<O2>", ir, "-o", optimized])
        checked(["llc-19", "-filetype=obj", "-relocation-model=pic", optimized, "-o", obj])
        checked(["cc", "-O2", "-Wl,--gc-sections", obj, *objects,
                 root / "tests/record_container_field_probe.c", root / "tests/record_field_release_probe.c",
                 *[f"-Wl,--wrap={symbol}" for symbol in ("malloc", "calloc", "realloc", "free")], "-o", executable])
        data = b"137\n"
        original = checked([elf], input=data, capture_output=True).stdout
        traced = checked([executable], input=data, capture_output=True)
        assert traced.stdout == original, (case, traced)
        counters = {}
        for line in traced.stderr.decode().splitlines():
            kind, value = line.split(" ", 1)
            counters[kind] = json.loads(value)
        (output / f"{case}.stderr").write_bytes(traced.stderr)
        assert counters["probe"]["allocations"] == counters["probe"]["frees"]
        assert counters["owners"]["cleanup_depth_at_exit"] == 0
        report["cases"][case] = {"native_sha256": sha(elf), "ir_sha256": sha(source),
                                  "trace_sha256": sha(executable), "input": 137, **counters}
    (output / "trace.json").write_text(json.dumps(report, indent=2) + "\n")
    print(f"{len(report['cases'])} ownership trace cases")


if __name__ == "__main__":
    main()
