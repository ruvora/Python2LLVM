"""Trace actual V168 application ownership and storage allocation paths."""

import argparse
import json
from pathlib import Path
import subprocess

from benchmark import save
from benchmark_reference_dicts import digest


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("sources", type=Path)
    parser.add_argument("growth_source", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    folder = args.output.resolve()
    folder.mkdir(parents=True, exist_ok=True)
    tests = Path(__file__).resolve().parent
    back = tests.parent / "src/backend"
    ref = folder / "elements.o"
    strings = folder / "strings.o"
    trace = folder / "trace.o"
    packed_trace = folder / "trace-packed.o"
    allocator = folder / "allocator.o"
    for source, obj, flags in (
        (back / "ref_list_support.c", ref, ["-DPYR_REF_ELEMENT_EXPORTS", "-DPYR_TRACE_REF_ELEMENTS"]),
        (back / "string_support.c", strings, ["-DPYR_REFERENCE_LIST_STRINGS", "-DPYR_STRING_COPY_TRACE"]),
        (tests / "reference_dict_trace.c", trace, []),
        (tests / "reference_dict_trace.c", packed_trace, ["-DPYR_STRDICT_PACKED_VALUES"]),
        (tests / "list_allocator_trace.c", allocator, ["-DPYR_TRACE_REF_ELEMENTS", "-DPYR_TRACE_DICT_STORAGE"]),
    ):
        subprocess.run(["cc", "-O2", "-ffunction-sections", "-Wall", "-Wextra", *flags,
                        "-c", source, "-o", obj], check=True)
    cases = [
        ("static", args.sources / "fixed-key.py", 64),
        ("unique", args.growth_source, 64),
        ("shared", args.sources / "shared-retained.py", 64),
        ("small-range", args.sources / "small-range.py", 64),
        ("compaction", args.sources / "compaction.py", 256),
    ]
    result = {"compiler_sha256": digest(args.compiler), "cases": {}}
    wraps = ["malloc", "calloc", "realloc", "free", "pyr_native_strrefdict_set", "pyr_native_strrefdict_replace"]
    for name, source, n in cases:
        app = folder / name
        subprocess.run([args.compiler, "build", source, "-O2", "-o", app], check=True)
        stride = json.loads(Path(f"{app}.json").read_text())["native_reference_dict_entry_stride"]
        table_trace = packed_trace if stride == 48 else trace
        instrumented = folder / f"{name}-instrumented"
        objects = [obj for obj in sorted(folder.glob(f"{name}.*.o"))
                   if not obj.name.endswith((".ref_list.o", ".string.o"))]
        subprocess.run(["cc", "-pie", "-Wl,--gc-sections", *[f"-Wl,--wrap={fn}" for fn in wraps],
                        f"{app}.o", *objects, ref, strings, table_trace, allocator, "-o", instrumented], check=True)
        ordinary = subprocess.run([app], input=f"{n}\n", capture_output=True, text=True, check=True)
        measured = subprocess.run([instrumented], input=f"{n}\n", capture_output=True, text=True, check=True)
        assert ordinary.stdout == measured.stdout and ordinary.stderr == "", name
        records = [json.loads(line) for line in measured.stderr.splitlines()]
        counters = {key: value for record in records for key, value in record.items()}
        assert counters["live_at_exit"] == 0, (name, records)
        if name in ("static", "unique"):
            assert counters["element_retains"] == counters["element_releases"] == 0, (name, records)
            assert counters["key_copy_bytes"] == counters["element_copied_bytes"] == 0, (name, records)
        if name == "unique":
            assert counters["key_moves"] == counters["value_moves"] == n, (name, records)
        if name == "shared":
            assert counters["element_retains"] > 0 and counters["element_releases"] > 0, (name, records)
        result["cases"][name] = {"n": n, "entry_stride": stride,
                                 "elf_sha256": digest(app), "instrumented_sha256": digest(instrumented),
                                 "counters": records}
    save(folder / "results.json", result)


if __name__ == "__main__":
    main()
