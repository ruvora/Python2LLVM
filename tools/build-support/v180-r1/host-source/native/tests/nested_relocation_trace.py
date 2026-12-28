"""Measure the relocation of outer slots using instrumented production C storage."""

import json
import os
from pathlib import Path
import sys

from benchmark_record_field_release import checked, sha


def main(build, output, cases=("C08", "C10")):
    output.mkdir()
    root = Path(__file__).resolve().parent
    backend = root.parent / "src/backend"
    manifest = json.loads((build / "built.json").read_bytes())
    probe = root / "nested_relocation_probe.c"
    allocator = root / "record_container_field_probe.c"
    report = {"compiler_sha256": manifest["compiler_sha256"], "cases": {}}
    probes = (("C08", "PYR_NESTED_TRACE_GROWTH"), ("C09", "PYR_NESTED_TRACE_LOOKUP"),
              ("C10", "PYR_NESTED_TRACE_TABLE"))
    for case, variable in probes:
        if case not in cases:
            continue
        folder = build / case
        elf = output / case
        workload = manifest["cases"][case]
        product = folder / "native"
        assert sha(product) == workload["elfs"]["native"]
        support = [path for path in folder.glob("native.*.o")
                   if path.name != "native.strrecord_dict.o"]
        support.append(build / "record_list.o")
        wrappers = ["malloc", "calloc", "realloc", "free",
                    "pyr_native_list_reserve_one", "pyr_native_list_slice", "pyr_native_list_release",
                    "pyr_native_strrecord_dict_set_take", "pyr_native_strrecord_dict_find_parts",
                    "pyr_native_strrecord_dict_retain"]
        checked(["cc", "-O2", "-ffunction-sections", "-I", backend, "-Wl,--gc-sections",
                 folder / "native.o", *support, probe, allocator,
                 *[f"-Wl,--wrap={symbol}" for symbol in wrappers], "-o", elf])
        trial = checked([elf], capture_output=True, input=b"137\n", env={**os.environ, variable: "1"})
        assert trial.stdout == workload["smoke"]["137"].encode()
        counters = dict((name, json.loads(raw)) for name, raw in (
            line.split(" ", 1) for line in trial.stderr.decode().splitlines()))
        checks = counters["relocation"]
        if case == "C08":
            assert checks["list_growths"] and checks["checked_list_slots"], checks
            assert checks["list_slices"] == 1 and checks["sliced_slots"] == 137, checks
        elif case == "C09":
            assert 0 < checks["dictionary_searches"] < 137, checks
            assert checks["dictionary_retains"] < 137, checks
        else:
            assert checks["compactions"] and checks["table_relocations"] and checks["checked_table_rows"], checks
        report["cases"][case] = {"native_sha256": sha(product), "trace_sha256": sha(elf), "checks": counters}
    (output / "trace.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print("Nested container probes passed for", ", ".join(report["cases"]))


if __name__ == "__main__":
    source, output = map(Path, sys.argv[1:3])
    main(source, output, sys.argv[3:] or ("C08", "C10"))
